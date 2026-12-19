use crate::{
    Desk, LOCK, LinkError, SOCKET, SendError, Target,
    port::{Port, PortInfo, Source, scan},
    runtime_dir, server,
    settings::{Keeper, Settings},
    surface::Surface,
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
    /// From the keyboard's own port, or the mixer's.
    Heard(Source, u64, Vec<u8>),
    /// That port has nothing more to say.
    Ended(Source, u64),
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
        engine.ports().surface.clone_from(&chosen.surface);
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
            surface: Surface::default(),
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

/// The ports to ask for a recorder, in turn.
fn candidates(
    target: &Target,
    chosen: &Settings,
    found: Vec<PortInfo>,
) -> Result<Vec<PortInfo>, &'static str> {
    // The mixer is nobody's recorder, unless it was named as one.
    let mixer = chosen.surface.as_ref().filter(|_| !matches!(target, Target::Named(_)));
    let others = |port: &PortInfo| mixer != Some(&port.name);
    let only_mixer = !found.is_empty() && !found.iter().any(others);
    let mut found = target.matching(found.into_iter().filter(others).collect());
    // Ask a synthesizer for a recorder only after all others.
    found.sort_by_key(|p| chosen.names().any(|name| *name == p.name));
    match target {
        _ if !found.is_empty() => Ok(found),
        Target::Named(_) => Err("The chosen MIDI interface is not plugged in."),
        _ if only_mixer => {
            Err("The only MIDI interface that is plugged in is chosen as the mixer. Plug in the recorder's.")
        }
        _ => Err("No MIDI interface is plugged in."),
    }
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
    surface: Surface,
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
                    Event::Heard(Source::Keyboard, generation, bytes)
                        if generation == self.synths.generation() =>
                    {
                        lock(&self.shared.engine).keyboard(&bytes, self.shared.now());
                    }
                    Event::Ended(Source::Keyboard, generation) if generation == self.synths.generation() => {
                        self.synths.keyboard_closed();
                        lock(&self.shared.engine).keyboard_gone(self.shared.now());
                    }
                    Event::Heard(Source::Surface, generation, bytes)
                        if generation == self.surface.generation() =>
                    {
                        lock(&self.shared.engine).surface_moved(&bytes, self.shared.now());
                    }
                    Event::Ended(Source::Surface, generation) if generation == self.surface.generation() => {
                        self.surface.close();
                    }
                    Event::Settings(trouble) => {
                        self.unsaved = trouble;
                        self.look_after_synths();
                    }
                    Event::Bytes(..) | Event::Closed(..) => {}
                    Event::Heard(..) | Event::Ended(..) | Event::Wake => {}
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
        let old = &self.chosen;
        let same =
            ports.keyboard == old.keyboard && ports.surface == old.surface && ports.synths == old.synths;
        let chosen = (!same).then(|| Settings {
            keyboard: ports.keyboard.clone(),
            surface: ports.surface.clone(),
            synths: ports.synths.clone(),
        });
        if same && engine.state().surface.open != self.surface.is_open() {
            // It ended, or was chosen away and back before anybody looked.
            engine.surface_open(self.surface.is_open());
        }
        let lamps = engine.lamps();
        self.shared.publish(&engine);
        // Writing can wait for the cable, so let others use the engine.
        drop(engine);
        if let Some(chosen) = chosen {
            self.choose(chosen);
        }
        // What the recorder's port holds down once the notes are sent. Its
        // own record follows only what was sent.
        let mut after = self.recorder_keys.clone();
        let mut notes = Vec::new();
        for played in &played {
            match &self.chosen.synths[usize::from(played.channel)] {
                _ if played.ends_nothing => {}
                Some(name) if self.port.as_ref().is_none_or(|port| port.name() != name) => {
                    self.synths.play(name, played);
                }
                _ if played.synth_only => {}
                // While a recorder is being looked for, any device may be
                // there. But a key that sounds there ends there.
                _ if !online && !after.ends(&played.message) => {}
                // The release of a key that was struck elsewhere says nothing here.
                _ if !after.follow(&played.message) => {}
                _ => notes.push(&played.message),
            }
        }
        if !self.surface.light(&lamps) {
            // Opened again at the next look, with all its lamps.
            self.surface.close();
        }
        let Some(port) = &mut self.port else { return };
        // Notes first: a question to the recorder takes several milliseconds.
        for note in notes {
            if let Err(error) = port.send(note) {
                // A strike may have arrived in part, a release is owed.
                if !self.recorder_keys.ends(note) {
                    self.recorder_keys.follow(note);
                }
                let why = format!("{} stopped working: {error}.", port.name());
                return self.lost(&why);
            }
            self.recorder_keys.follow(note);
        }
        if let Some(error) = messages.iter().find_map(|m| port.send(m).err()) {
            let why = format!("{} stopped working: {error}.", port.name());
            self.lost(&why);
        }
    }

    /// Opens and closes ports after the user chose others, and keeps the choice.
    fn choose(&mut self, chosen: Settings) {
        // What sounds at the recorder's port ends there.
        let gone: Vec<_> = (0..16).map(|i| chosen.synths[i] != self.chosen.synths[i]).collect();
        let offs = self.recorder_keys.release(|channel| gone[usize::from(channel)]);
        if let Some(port) = &mut self.port
            && let Some((sent, error)) =
                offs.iter().enumerate().find_map(|(i, off)| Some((i, port.send(off).err()?)))
        {
            // What did not go is owed, as is all else that sounds there.
            let why = format!("{} stopped working: {error}.", port.name());
            self.synths.owe(port.name(), offs[sent..].to_vec());
            self.lost(&why);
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
        let before = self.surface.generation();
        let chosen = self.chosen.surface.as_deref();
        troubles.extend(self.surface.look_after(chosen, &self.present, recorder, &self.shared.events));
        let surface = (self.surface.generation() != before).then(|| self.surface.is_open());
        troubles.extend(self.unsaved.clone());
        let names = |list: &[PortInfo]| list.iter().map(|p| p.name.clone()).collect();
        let mut engine = lock(&self.shared.engine);
        engine.keyboard_apart(self.synths.has_keyboard());
        if let Some(open) = surface {
            engine.surface_open(open);
        }
        let ports = engine.ports();
        ports.inputs = names(&self.present.inputs);
        ports.outputs = names(&self.present.outputs);
        ports.troubles = troubles;
        ports.recorder = self.port.as_ref().map(|port| port.name().into());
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
        let found = match candidates(&self.target, &self.chosen, found) {
            Ok(found) => found,
            Err(why) => return self.lost(why),
        };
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

/// The engine's own model of the recorder, for a worker that is online.
#[cfg(test)]
#[allow(dead_code)]
#[path = "../../vs-engine/tests/common/mod.rs"]
mod common;

/// Steps of the worker taken one by one, so that a port can stop taking
/// bytes at a chosen moment.
#[cfg(test)]
mod tests {
    use super::{common::Bench, *};
    use std::{
        fs::OpenOptions,
        io::{Read, Write},
        os::unix::fs::OpenOptionsExt,
        process::Command as Process,
    };
    use vs_engine::{Event as Message, Note, SongCommand};
    use vs_proto::{Incoming, Parser};

    const ON: [u8; 3] = [0x90, 60, 100];
    const OFF: [u8; 3] = [0x80, 60, 0];
    /// What fills a pipe. It is not a channel message.
    const FILLER: u8 = 0xF8;

    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("vs-worker-unit-{}-{name}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        /// A pipe and its reading end, which does not wait for bytes.
        fn pipe(&self, name: &str) -> (String, File) {
            let path = self.0.join(name);
            assert!(Process::new("mkfifo").arg(&path).status().unwrap().success());
            let path = path.to_str().unwrap().to_owned();
            let end = OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(&path).unwrap();
            (path, end)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    /// The recorder's port as a pipe.
    fn recorder(path: &str) -> Port {
        Port::Pipes { output: OpenOptions::new().write(true).custom_flags(0o4000).open(path).unwrap() }
    }

    /// As `Link::start` makes it, without its thread and its socket.
    fn worker(engine: Engine, now: Duration, port: Option<Port>) -> Worker {
        let (events, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            published: Mutex::new(Published {
                state: Arc::new(engine.state().clone()),
                version: 1,
                closing: false,
            }),
            engine: Mutex::new(engine),
            changed: Condvar::new(),
            events,
            started: Instant::now() - now,
            on_change: None,
        });
        Worker {
            shared,
            inbox,
            target: Target::Pipes { rx: "none".into(), tx: "none".into() },
            port,
            generation: 0,
            opened: Duration::ZERO,
            next_scan: Duration::ZERO,
            turn: 0,
            synths: Synths::default(),
            surface: Surface::default(),
            present: Present::default(),
            recorder_keys: Keys::default(),
            keeper: None,
            chosen: Settings::default(),
            unsaved: None,
            due: None,
        }
    }

    /// A worker whose recorder answered, with its port at `path`.
    fn online(path: &str) -> Worker {
        let bench = Bench::online();
        worker(bench.engine, bench.now, Some(recorder(path)))
    }

    /// The command, and what the worker does with it at once.
    fn command(worker: &mut Worker, command: Command) {
        worker.shared.command(command).unwrap();
        worker.transmit();
    }

    fn play(worker: &mut Worker) {
        let note = Note { channel: 0, key: 60, start: 0, length: 380, velocity: 100 };
        command(worker, Command::Song(SongCommand::Notes { remove: vec![], add: vec![note] }));
        command(worker, Command::Song(SongCommand::Play));
    }

    fn drain(end: &mut File) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut buffer = [0; 4096];
        while let Ok(n @ 1..) = end.read(&mut buffer) {
            bytes.extend(&buffer[..n]);
        }
        bytes
    }

    /// The channel messages among what came, without the questions to the recorder.
    fn notes(end: &mut File) -> Vec<Vec<u8>> {
        let mut parser = Parser::default();
        let channel = |byte| match parser.feed(byte)? {
            Incoming::Channel { status, a, b } => Some(Message { tick: 0, status, a, b }.message()),
            _ => None,
        };
        drain(end).into_iter().filter_map(channel).collect()
    }

    /// Leaves no room in the pipe.
    fn fill(path: &str) {
        let mut pipe = OpenOptions::new().write(true).custom_flags(0o4000).open(path).unwrap();
        for size in [4096, 1] {
            while pipe.write(&vec![FILLER; size]).is_ok() {}
        }
    }

    #[test]
    fn a_release_the_recorder_could_not_take_is_sent_when_it_is_back() {
        let _alone = crate::alone();
        let folder = Folder::new("full");
        let (path, mut heard) = folder.pipe("recorder");
        let mut worker = online(&path);
        play(&mut worker);
        assert_eq!(notes(&mut heard), [ON]);
        fill(&path);
        command(&mut worker, Command::Song(SongCommand::Stop));
        assert!(worker.port.is_none(), "a port that takes nothing is given up");
        assert!(drain(&mut heard).iter().all(|b| *b == FILLER));
        worker.adopt(recorder(&path));
        assert_eq!(notes(&mut heard), [OFF]);
        worker.release_recorder_keys();
        assert_eq!(notes(&mut heard), [[0; 3]; 0], "once");
    }

    #[test]
    fn a_release_for_a_channel_that_moved_is_sent_when_the_recorder_is_back() {
        let _alone = crate::alone();
        let folder = Folder::new("moved");
        let ((path, mut heard), (synth, mut at_synth)) = (folder.pipe("recorder"), folder.pipe("synth"));
        let mut worker = online(&path);
        play(&mut worker);
        assert_eq!(notes(&mut heard), [ON]);
        fill(&path);
        command(&mut worker, Command::Synth { channel: 0, port: Some(synth) });
        assert!(worker.port.is_none(), "a port that takes nothing is given up");
        assert!(drain(&mut heard).iter().all(|b| *b == FILLER));
        worker.adopt(recorder(&path));
        assert_eq!(notes(&mut heard), [OFF]);
        assert_eq!(notes(&mut at_synth), [[0; 3]; 0], "the synthesizer never had the key");
    }

    /// A synthesizer's port becomes the keyboard while it sounds a key of the
    /// keyboard before.
    #[test]
    fn a_port_that_becomes_the_keyboard_gets_the_release_of_the_one_before() {
        let _alone = crate::alone();
        let folder = Folder::new("keyboard");
        let ((keys, _at_keys), (synth, mut at_synth)) = (folder.pipe("keys"), folder.pipe("synth"));
        let mut worker = worker(Engine::new(0x10), Duration::ZERO, None);
        command(&mut worker, Command::Keyboard { port: Some(keys) });
        command(&mut worker, Command::Synth { channel: 0, port: Some(synth.clone()) });
        lock(&worker.shared.engine).keyboard(&ON, worker.shared.now());
        worker.transmit();
        assert_eq!(drain(&mut at_synth), ON);
        command(&mut worker, Command::Keyboard { port: Some(synth) });
        assert!(worker.synths.has_keyboard());
        // What the port is told, its new reader can take as well.
        let mut told = Vec::new();
        let start = Instant::now();
        while told.len() < 3 && start.elapsed() < Duration::from_secs(2) {
            told.extend(drain(&mut at_synth));
            for event in worker.inbox.try_iter() {
                if let Event::Heard(_, _, bytes) = event {
                    told.extend(bytes);
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(told, OFF);
    }

    /// A worker with the recorder's port and a mixer, and the ends of the
    /// recorder's pipe and of the one with the mixer's lamps.
    fn with_mixer(folder: &Folder) -> (Worker, File, (String, File)) {
        let ((path, heard), (mixer, _)) = (folder.pipe("recorder"), folder.pipe("mixer"));
        let lamps = folder.pipe("lamps");
        let mut worker = online(&path);
        worker.surface = Surface::with_lamps(&mixer, &lamps.0, &worker.shared.events);
        worker.chosen.surface = Some(mixer.clone());
        worker.next_scan = Duration::MAX;
        let mut engine = lock(&worker.shared.engine);
        engine.command(Command::Surface { port: Some(mixer) }, worker.shared.now()).unwrap();
        engine.surface_open(true);
        drop(engine);
        (worker, heard, lamps)
    }

    #[test]
    fn the_mixers_lamps_show_the_recorders_tracks() {
        let _alone = crate::alone();
        let folder = Folder::new("lamps");
        let (mut worker, _heard, (path, mut lamps)) = with_mixer(&folder);
        worker.transmit();
        let first = drain(&mut lamps);
        assert_eq!(first.len(), 3 * 18, "all of them once");
        assert!(first.chunks(3).any(|lamp| lamp == [0x90, 25, 127]), "the bank that it works");
        worker.transmit();
        assert!(drain(&mut lamps).is_empty());
        command(&mut worker, Command::Track { track: 0, status: vs_proto::TrackStatus::Arm });
        assert_eq!(drain(&mut lamps), [0x90, 3, 127]);

        // One that takes nothing any more is closed, and opened at the next look.
        fill(&path);
        command(&mut worker, Command::Track { track: 0, status: vs_proto::TrackStatus::Play });
        assert!(!worker.surface.is_open());
        worker.transmit();
        assert!(!lock(&worker.shared.engine).state().surface.open);
    }

    #[test]
    fn only_the_mixer_that_is_open_now_is_heard() {
        let _alone = crate::alone();
        let folder = Folder::new("heard");
        let after = |events: Vec<Event>| {
            let (worker, _heard, _lamps) = with_mixer(&folder);
            let shared = worker.shared.clone();
            events.into_iter().chain([Event::Stop]).for_each(|event| shared.events.send(event).unwrap());
            worker.run();
            for name in ["recorder", "mixer", "lamps"] {
                fs::remove_file(folder.0.join(name)).unwrap();
            }
            let surface = lock(&shared.engine).state().surface.clone();
            (surface.open, surface.at[0][3])
        };
        let moved = |generation| Event::Heard(Source::Surface, generation, vec![0xB0, 19, 64]);
        assert_eq!(after(vec![moved(1)]), (true, Some(64)));
        assert_eq!(after(vec![moved(0)]), (true, None), "that is from the one before");
        assert_eq!(after(vec![Event::Ended(Source::Surface, 0)]), (true, None));
        let ended = vec![moved(1), Event::Ended(Source::Surface, 1), moved(1)];
        assert_eq!(after(ended), (false, None));
    }

    /// Nobody looked in between, so the port was never closed.
    #[test]
    fn a_mixer_that_is_chosen_away_and_back_at_once_stays_open() {
        let _alone = crate::alone();
        let folder = Folder::new("back");
        let (mut worker, _heard, _lamps) = with_mixer(&folder);
        let chosen = worker.chosen.surface.clone();
        worker.shared.command(Command::Surface { port: None }).unwrap();
        worker.shared.command(Command::Surface { port: chosen }).unwrap();
        assert!(!lock(&worker.shared.engine).state().surface.open);
        worker.transmit();
        assert!(worker.surface.is_open() && lock(&worker.shared.engine).state().surface.open);
    }

    /// Asking the mixer for a recorder would close it as a mixer.
    #[test]
    fn the_mixer_is_not_asked_for_a_recorder() {
        let asked = |target: Target, chosen: &Settings, names: &[&str]| {
            let found = names.iter().map(|name| PortInfo::unplugged(name)).collect();
            let found = candidates(&target, chosen, found)?;
            Ok::<_, &str>(found.into_iter().map(|p| p.name).collect::<Vec<_>>())
        };
        let mut chosen = Settings::default();
        let both = ["MIDI Mix", "UM-ONE"];
        assert_eq!(asked(Target::Auto, &chosen, &both).unwrap(), both);
        chosen.surface = Some("MIDI Mix".into());
        assert_eq!(asked(Target::Auto, &chosen, &both).unwrap(), ["UM-ONE"]);
        let only =
            "The only MIDI interface that is plugged in is chosen as the mixer. Plug in the recorder's.";
        assert_eq!(asked(Target::Auto, &chosen, &both[..1]), Err(only));
        assert_eq!(asked(Target::Auto, &chosen, &[]), Err("No MIDI interface is plugged in."));
        let named = |name: &str| Target::Named(name.into());
        assert_eq!(asked(named("midi"), &chosen, &both).unwrap(), ["MIDI Mix"], "it was named");
        let missing = "The chosen MIDI interface is not plugged in.";
        assert_eq!(asked(named("other"), &chosen, &both), Err(missing));
    }
}
