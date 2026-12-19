use crate::{
    Desk, LOCK, LinkError, SOCKET, SendError, Target,
    port::{Port, PortInfo, scan},
    runtime_dir, server,
    settings::{Keeper, Settings},
    synths::{Present, Synths},
};
use std::{
    fs::{self, File, Permissions, TryLockError},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        net::UnixListener,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use vs_engine::{Command, Engine, Keys, Link as Status, State};

const BUSY: Duration = Duration::from_millis(2);
const IDLE: Duration = Duration::from_millis(20);
/// How often to look at which interfaces are plugged in.
const SCAN: Duration = Duration::from_secs(1);
/// How long a silent port is kept. Then the next one is tried, or the same one
/// is opened again: after a USB reset an open port can stay silent.
const TURN: Duration = Duration::from_secs(5);

pub(crate) enum Event {
    Bytes(u64, Vec<u8>),
    Closed(u64, String),
    /// From the keyboard's own port.
    Keys(u64, Vec<u8>),
    KeyboardClosed(u64),
    /// The settings were written, or could not be.
    Settings(Option<String>),
    /// A command is waiting in the engine.
    Wake,
    Stop,
}

type Waker = Box<dyn Fn() + Send + Sync>;

pub struct Options {
    pub target: Target,
    /// `None` uses [`runtime_dir`].
    pub runtime_dir: Option<PathBuf>,
    /// Where the chosen ports are kept, as from [`settings_file`](crate::settings_file).
    /// `None` forgets them.
    pub settings: Option<PathBuf>,
    /// Called after every change of the state, from the MIDI thread.
    pub on_change: Option<Waker>,
}

impl From<Target> for Options {
    fn from(target: Target) -> Self {
        Self { target, runtime_dir: None, settings: None, on_change: None }
    }
}

/// State shared by the MIDI thread, the socket and the window.
pub(crate) struct Shared {
    engine: Mutex<Engine>,
    published: Mutex<Published>,
    changed: Condvar,
    events: Sender<Event>,
    started: Instant,
    on_change: Option<Waker>,
}

struct Published {
    state: Arc<State>,
    version: u64,
    closing: bool,
}

/// A panic elsewhere must not take the MIDI connection with it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn state(&self) -> Arc<State> {
        lock(&self.published).state.clone()
    }

    pub fn command(&self, command: Command) -> Result<u64, SendError> {
        let mut engine = lock(&self.engine);
        let number = engine.command(command, self.now())?;
        self.publish(&engine);
        drop(engine);
        self.events.send(Event::Wake).map_err(|e| SendError::Disconnected(e.to_string()))?;
        Ok(number)
    }

    fn publish(&self, engine: &Engine) {
        let mut published = lock(&self.published);
        if *published.state == *engine.state() {
            return;
        }
        published.state = Arc::new(engine.state().clone());
        published.version += 1;
        drop(published);
        self.changed.notify_all();
        if let Some(wake) = &self.on_change {
            wake();
        }
    }

    /// Waits for a state newer than `version`, or returns the current one after
    /// `limit`. `None` when the link closes.
    pub fn wait(&self, version: u64, limit: Duration) -> Option<(u64, Arc<State>)> {
        let same = |published: &mut Published| published.version == version && !published.closing;
        let published = lock(&self.published);
        let (published, _) =
            self.changed.wait_timeout_while(published, limit, same).unwrap_or_else(PoisonError::into_inner);
        (!published.closing).then(|| (published.version, published.state.clone()))
    }

    pub fn closing(&self) -> bool {
        lock(&self.published).closing
    }
}

/// Owns the recorder's MIDI port until it is dropped.
pub struct Link {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
    socket: PathBuf,
    _lock: File,
}

impl Link {
    pub fn start(options: impl Into<Options>) -> Result<Self, LinkError> {
        let Options { target, runtime_dir: dir, settings, on_change } = options.into();
        let dir = dir.map_or_else(runtime_dir, Ok)?;
        let lock = claim(&dir)?;
        let socket = dir.join(SOCKET);
        let listener = listen(&socket)?;
        let (events, inbox) = mpsc::channel();
        let events_for_keeper = events.clone();
        let mut engine = Engine::new(0x10);
        // With settings that cannot be read it starts without, and says so.
        let (chosen, broken) =
            match settings.as_deref().map_or_else(|| Ok(Settings::default()), Settings::load) {
                Ok(chosen) => (chosen, None),
                Err(why) => (Settings::default(), Some(why)),
            };
        engine.ports().keyboard.clone_from(&chosen.keyboard);
        engine.ports().synths.clone_from(&chosen.synths);
        engine.ports().troubles.extend(broken.clone());
        let shared = Arc::new(Shared {
            published: Mutex::new(Published {
                state: Arc::new(engine.state().clone()),
                version: 1,
                closing: false,
            }),
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            events,
            started: Instant::now(),
            on_change,
        });
        let told = {
            let events = events_for_keeper;
            // The worker is gone only while the program is closing.
            move |trouble| _ = events.send(Event::Settings(trouble))
        };
        let keeper =
            settings.map(|path| Keeper::start(path.clone(), told).map_err(|e| LinkError::Io(path, e)));
        let worker = Worker {
            shared: shared.clone(),
            inbox,
            target,
            port: None,
            generation: 0,
            opened: Duration::ZERO,
            next_scan: Duration::ZERO,
            turn: 0,
            synths: Synths::default(),
            present: Present::default(),
            recorder_keys: Keys::default(),
            keeper: keeper.transpose()?,
            chosen,
            unsaved: broken,
            due: None,
        };
        let io = |e| LinkError::Io(socket.clone(), e);
        let worker = thread::Builder::new().name("vs-midi".into()).spawn(move || worker.run()).map_err(io)?;
        server::spawn(listener, shared.clone()).map_err(io)?;
        Ok(Self { shared, worker: Some(worker), socket, _lock: lock })
    }
}

impl Desk for Link {
    fn state(&self) -> Arc<State> {
        self.shared.state()
    }

    /// Returns once the command is accepted. The state shows its result.
    fn send(&self, command: Command) -> Result<u64, SendError> {
        self.shared.command(command)
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        lock(&self.shared.published).closing = true;
        self.shared.changed.notify_all();
        let stopped = self.shared.events.send(Event::Stop).is_ok();
        if let Some(worker) = self.worker.take().filter(|_| stopped) {
            // A panic there was already printed by the panic handler.
            let _ = worker.join();
        }
        // Wakes the listener so that it sees `closing` and ends.
        drop(std::os::unix::net::UnixStream::connect(&self.socket));
        if let Err(e) = fs::remove_file(&self.socket) {
            eprintln!("{}: {e}", self.socket.display());
        }
    }
}

/// Takes the lock that only one program at a time can hold.
fn claim(dir: &Path) -> Result<File, LinkError> {
    let io = |path: &Path| {
        let path = path.to_owned();
        move |e| LinkError::Io(path, e)
    };
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(io(dir))?;
        fs::set_permissions(dir, Permissions::from_mode(0o700)).map_err(io(dir))?;
    }
    let path = dir.join(LOCK);
    let file = File::options().create(true).truncate(false).write(true).open(&path).map_err(io(&path))?;
    let folder = fs::symlink_metadata(dir).map_err(io(dir))?;
    // We own files we create, so a different owner means someone else's folder.
    let mine = file.metadata().map_err(io(&path))?.uid() == folder.uid();
    if !folder.is_dir() || !mine || folder.mode() & 0o077 != 0 {
        return Err(LinkError::Unsafe(dir.into()));
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(TryLockError::WouldBlock) => Err(LinkError::InUse),
        Err(TryLockError::Error(e)) => Err(LinkError::Io(path, e)),
    }
}

/// We hold the lock, so a socket file that exists was left by a crash.
fn listen(path: &Path) -> Result<UnixListener, LinkError> {
    let io = |e| LinkError::Io(path.into(), e);
    if path.exists() {
        fs::remove_file(path).map_err(io)?;
    }
    let listener = UnixListener::bind(path).map_err(io)?;
    fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(io)?;
    Ok(listener)
}

struct Worker {
    shared: Arc<Shared>,
    inbox: Receiver<Event>,
    target: Target,
    port: Option<Port>,
    generation: u64,
    opened: Duration,
    next_scan: Duration,
    /// Which of several interfaces is tried next.
    turn: usize,
    synths: Synths,
    present: Present,
    /// Keys of the song that sound at the recorder's port.
    recorder_keys: Keys,
    keeper: Option<Keeper>,
    /// The choice that the open ports follow.
    chosen: Settings,
    /// Why the settings could not be read or written.
    unsaved: Option<String>,
    /// When the song's next note is due.
    due: Option<Duration>,
}

impl Worker {
    fn run(mut self) {
        loop {
            self.look_after_port();
            self.transmit();
            let wait = if lock(&self.shared.engine).busy() { BUSY } else { IDLE };
            let wait = self.due.map_or(wait, |due| wait.min(due.saturating_sub(self.shared.now())));
            let first = match self.inbox.recv_timeout(wait) {
                Ok(event) => event,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let queued: Vec<_> = self.inbox.try_iter().collect();
            for event in std::iter::once(first).chain(queued) {
                match event {
                    Event::Bytes(generation, bytes) if generation == self.generation => {
                        lock(&self.shared.engine).receive(&bytes, self.shared.now());
                    }
                    Event::Closed(generation, why) if generation == self.generation => self.lost(&why),
                    Event::Keys(generation, bytes) if generation == self.synths.generation() => {
                        lock(&self.shared.engine).keyboard(&bytes, self.shared.now());
                    }
                    Event::KeyboardClosed(generation) if generation == self.synths.generation() => {
                        self.synths.keyboard_closed();
                        lock(&self.shared.engine).keyboard_gone(self.shared.now());
                    }
                    Event::Settings(trouble) => {
                        self.unsaved = trouble;
                        self.look_after_synths();
                    }
                    Event::Bytes(..) | Event::Closed(..) => {}
                    Event::Keys(..) | Event::KeyboardClosed(_) | Event::Wake => {}
                    Event::Stop => {
                        lock(&self.shared.engine).silence();
                        self.transmit();
                        // Whatever still sounds at the recorder's port.
                        self.release_recorder_keys();
                        return;
                    }
                }
            }
            let engine = lock(&self.shared.engine);
            self.shared.publish(&engine);
        }
    }

    fn transmit(&mut self) {
        let mut engine = lock(&self.shared.engine);
        let messages = engine.poll(self.shared.now());
        let played = engine.played();
        self.due = engine.next_due();
        let online = engine.state().link == Status::Online;
        let ports = &engine.state().ports;
        let chosen = (ports.keyboard != self.chosen.keyboard || ports.synths != self.chosen.synths)
            .then(|| Settings { keyboard: ports.keyboard.clone(), synths: ports.synths.clone() });
        self.shared.publish(&engine);
        // Writing can wait for the cable, so let others use the engine.
        drop(engine);
        if let Some(chosen) = chosen {
            self.choose(chosen);
        }
        let mut notes = Vec::new();
        for played in &played {
            match &self.chosen.synths[usize::from(played.channel)] {
                Some(name) if self.port.as_ref().is_none_or(|port| port.name() != name) => {
                    self.synths.play(name, played);
                }
                _ if played.synth_only => {}
                // While a recorder is being looked for, any device may be
                // there. But a key that sounds there ends there.
                _ if !online && !self.recorder_keys.ends(&played.message) => {}
                // The release of a key that was struck elsewhere says nothing here.
                _ if !self.recorder_keys.follow(&played.message) => {}
                _ => notes.push(&played.message),
            }
        }
        let Some(port) = &mut self.port else { return };
        // Notes first: a question to the recorder takes several milliseconds.
        let messages = notes.into_iter().chain(&messages);
        if let Some(error) = messages.into_iter().find_map(|m| port.send(m).err()) {
            let why = format!("{} stopped working: {error}.", port.name());
            self.lost(&why);
        }
    }

    /// Opens and closes ports after the user chose others, and keeps the choice.
    fn choose(&mut self, chosen: Settings) {
        // What sounds at the recorder's port ends there.
        let gone: Vec<_> = (0..16).map(|i| chosen.synths[i] != self.chosen.synths[i]).collect();
        let offs = self.recorder_keys.release(|channel| gone[usize::from(channel)]);
        if let Some(port) = &mut self.port {
            // A port that fails is noticed with the next message.
            offs.iter().for_each(|off| _ = port.send(off));
        }
        self.chosen = chosen;
        if let Some(keeper) = &self.keeper {
            keeper.keep(&self.chosen);
        }
        self.look_after_synths();
    }

    fn look_after_synths(&mut self) {
        let recorder = self.port.as_ref().map(Port::name);
        let had_keyboard = self.synths.has_keyboard();
        let mut troubles = self.synths.look_after(&self.chosen, &self.present, recorder, &self.shared.events);
        if had_keyboard && !self.synths.has_keyboard() {
            // Unplugged: its keys will not be released by it any more.
            lock(&self.shared.engine).keyboard_gone(self.shared.now());
        }
        troubles.extend(self.unsaved.clone());
        let names = |list: &[PortInfo]| list.iter().map(|p| p.name.clone()).collect();
        let mut engine = lock(&self.shared.engine);
        engine.keyboard_apart(self.synths.has_keyboard());
        let ports = engine.ports();
        ports.inputs = names(&self.present.inputs);
        ports.outputs = names(&self.present.outputs);
        ports.troubles = troubles;
        self.shared.publish(&engine);
    }

    /// Ends what sounds at the recorder's port. What cannot be sent now is
    /// sent when the port is back.
    fn release_recorder_keys(&mut self) {
        let offs = self.recorder_keys.release(|_| true);
        let Some(port) = &mut self.port else { return };
        if offs.iter().any(|off| port.send(off).is_err()) {
            self.synths.owe(port.name(), offs);
        }
    }

    fn lost(&mut self, why: &str) {
        let offs = self.recorder_keys.release(|_| true);
        if let Some(port) = &self.port {
            self.synths.owe(port.name(), offs);
        }
        self.port = None;
        self.generation += 1;
        let mut engine = lock(&self.shared.engine);
        engine.lost(why);
        self.shared.publish(&engine);
    }

    fn look_after_port(&mut self) {
        let now = self.shared.now();
        if now < self.next_scan {
            return;
        }
        self.next_scan = now + SCAN;
        self.look_after_recorder(now);
        self.look_after_synths();
    }

    fn look_after_recorder(&mut self, now: Duration) {
        if let Target::Pipes { rx, tx } = &self.target {
            if self.port.is_none() {
                let events = self.shared.events.clone();
                match Port::open_pipes(rx, tx, self.generation + 1, events) {
                    Ok(port) => self.adopt(port),
                    Err(e) => self.lost(&format!("Waiting for the recorder model: {e}.")),
                }
            }
            return;
        }
        let found = match scan() {
            Ok(found) => {
                let both = found.both();
                self.present = Present { inputs: found.inputs, outputs: found.outputs };
                both
            }
            Err(e) => return self.lost(&e.to_string()),
        };
        if self.port.as_ref().is_some_and(|p| !p.present(&found)) {
            self.lost("The MIDI interface was unplugged.");
        }
        let status = lock(&self.shared.engine).state().link;
        match &self.port {
            Some(_) if status != Status::Silent || now - self.opened < TURN => return,
            _ => {}
        }
        self.open_next(found);
    }

    fn open_next(&mut self, found: Vec<PortInfo>) {
        let mut found = self.target.matching(found);
        // Ask a synthesizer for a recorder only after all others.
        found.sort_by_key(|p| self.chosen.names().any(|name| *name == p.name));
        if found.is_empty() {
            return self.lost(match &self.target {
                Target::Named(_) => "The chosen MIDI interface is not plugged in.",
                _ => "No MIDI interface is plugged in.",
            });
        }
        let info = found[self.turn % found.len()].clone();
        self.turn = (self.turn + 1) % found.len();
        // What sounds at the port from before ends there.
        self.release_recorder_keys();
        self.port = None;
        match Port::open(info, self.generation + 1, self.shared.events.clone()) {
            Ok(port) => self.adopt(port),
            Err(why) => self.lost(&why),
        }
    }

    fn adopt(&mut self, mut port: Port) {
        // What sounded there when it went away.
        let offs = self.synths.take_owed(port.name());
        if offs.iter().any(|off| port.send(off).is_err()) {
            self.synths.owe(port.name(), offs);
        }
        self.port = Some(port);
        self.generation += 1;
        self.opened = self.shared.now();
        let mut engine = lock(&self.shared.engine);
        // Keep showing what is wrong until a recorder answers here.
        if engine.state().link == Status::Silent {
            engine.reopened(self.opened);
        } else {
            engine.connected(self.opened);
        }
    }
}
