//! Synthesizers and a keyboard on ports of their own, as pipes.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    process::Command as Process,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    thread,
    time::{Duration, Instant},
};
use vs_engine::{Command, Note, Playback, SongCommand, State};
use vs_link::{Client, Desk, Link, Options, SongFiles, Target};

type Heard = Arc<Mutex<Vec<(Instant, Vec<u8>)>>>;

struct Bench(PathBuf);

impl Bench {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vs-synths-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn settings(&self) -> PathBuf {
        self.0.join("config/settings.json")
    }

    /// No recorder: its pipes do not exist.
    fn start(&self) -> Link {
        let start = Instant::now();
        loop {
            let link = Link::start(Options {
                target: Target::Pipes { rx: self.0.join("none"), tx: self.0.join("none") },
                runtime_dir: Some(self.0.join("runtime")),
                settings: Some(self.settings()),
                on_change: None,
            });
            match link {
                // Another test starts `mkfifo` just now. Until that program
                // runs, it holds a copy of the lock of the link before.
                Err(vs_link::LinkError::InUse) if start.elapsed() < Duration::from_secs(1) => {
                    thread::sleep(Duration::from_millis(5));
                }
                link => return link.unwrap(),
            }
        }
    }

    fn pipe(&self, name: &str) -> String {
        let path = self.0.join(name);
        assert!(Process::new("mkfifo").arg(&path).status().unwrap().success());
        path.to_str().unwrap().into()
    }

    /// A synthesizer that this test reads itself, and that does not wait for
    /// bytes.
    fn silent(&self, name: &str) -> (String, File) {
        let path = self.pipe(name);
        let end = OpenOptions::new().read(true).write(true).custom_flags(0o4000).open(&path).unwrap();
        (path, end)
    }

    /// A synthesizer that writes down what it is told, and when.
    fn synth(&self, name: &str) -> (String, Heard) {
        let path = self.pipe(name);
        // Open for writing too, so that it does not end between two writers.
        let mut pipe = OpenOptions::new().read(true).write(true).open(&path).unwrap();
        let heard = Heard::default();
        let list = heard.clone();
        thread::spawn(move || {
            let mut buffer = [0; 3];
            while pipe.read_exact(&mut buffer).is_ok() {
                list.lock().unwrap().push((Instant::now(), buffer.to_vec()));
            }
        });
        (path, heard)
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn until(desk: &dyn Desk, what: &str, check: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !check(&desk.state()) {
        assert!(start.elapsed() < Duration::from_secs(5), "no {what}: {:#?}", desk.state());
        thread::sleep(Duration::from_millis(2));
    }
}

fn wait(heard: &Heard, count: usize) -> Vec<Vec<u8>> {
    let start = Instant::now();
    loop {
        let list: Vec<_> = heard.lock().unwrap().iter().map(|(_, m)| m.clone()).collect();
        if list.len() >= count {
            return list;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{count} expected, {list:02X?}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn song(link: &dyn Desk, command: SongCommand) {
    link.send(Command::Song(command)).unwrap();
}

fn use_synth(link: &dyn Desk, channel: u8, port: Option<&str>) {
    link.send(Command::Synth { channel, port: port.map(Into::into) }).unwrap();
}

fn note(channel: u8, start: u32, length: u32, key: u8) -> Note {
    Note { start, length, channel, key, velocity: 100 }
}

fn add(link: &dyn Desk, notes: Vec<Note>) {
    song(link, SongCommand::Notes { remove: vec![], add: notes });
}

#[test]
fn every_key_is_released_on_the_port_it_was_struck_on() {
    let bench = Bench::new();
    let ((a, at_a), (b, at_b)) = (bench.synth("a"), bench.synth("b"));
    let link = bench.start();
    use_synth(&link, 0, Some(&a));
    use_synth(&link, 1, Some(&a));
    // One key is struck twice.
    let twice = note(1, 0, 380, 61);
    let notes = vec![note(0, 0, 380, 60), twice, twice, note(2, 0, 380, 62), note(0, 24, 300, 64)];
    add(&link, notes);
    song(&link, SongCommand::Play);
    let struck = [[0x90, 60, 100], [0x91, 61, 100], [0x91, 61, 100]];
    assert_eq!(wait(&at_a, 3), struck, "channel 3 has no port");
    use_synth(&link, 0, Some(&b));
    assert_eq!(wait(&at_a, 4)[3], [0x80, 60, 0]);
    assert_eq!(wait(&at_b, 1), [[0x90, 64, 100]]);
    assert_eq!(wait(&at_a, 4).len(), 4, "the other channel plays on");
    // The program ends while both ports sound.
    drop(link);
    assert_eq!(wait(&at_a, 6)[4..], [[0x81, 61, 0], [0x81, 61, 0]]);
    assert_eq!(wait(&at_b, 2), [[0x90, 64, 100], [0x80, 64, 0]]);
    thread::sleep(Duration::from_millis(50));
    assert_eq!((wait(&at_a, 6).len(), wait(&at_b, 2).len()), (6, 2), "and nothing else");
}

#[test]
fn the_choice_of_ports_is_kept() {
    let bench = Bench::new();
    let (a, heard) = bench.synth("a");
    let link = bench.start();
    use_synth(&link, 9, Some(&a));
    let mixer = bench.pipe("mixer");
    link.send(Command::Surface { port: Some(mixer.clone()) }).unwrap();
    let saved = || fs::read_to_string(bench.settings()).unwrap_or_default();
    until(&link, "settings", |_| saved().contains(&mixer));
    drop(link);

    let link = bench.start();
    assert_eq!(link.state().ports.synths[9].as_deref(), Some(&a[..]));
    assert_eq!(link.state().ports.surface, Some(mixer));
    until(&link, "the mixer", |s| s.surface.open);
    add(&link, vec![note(9, 0, 10, 36)]);
    until(&link, "open ports", |s| s.ports.troubles.is_empty());
    thread::sleep(Duration::from_millis(50));
    song(&link, SongCommand::Play);
    assert_eq!(wait(&heard, 2), [[0x99, 36, 100], [0x89, 36, 0]]);
    drop(link);

    fs::write(bench.settings(), "{ not json").unwrap();
    let link = bench.start();
    until(&link, "complaint", |s| s.ports.troubles.iter().any(|t| t.contains("settings.json")));
    thread::sleep(Duration::from_millis(50));
    assert_eq!(fs::read_to_string(bench.settings()).unwrap(), "{ not json", "left for the user to mend");
    use_synth(&link, 0, Some(&a));
    until(&link, "end of the complaint", |s| s.ports.troubles.is_empty());
    let before = fs::read_to_string(bench.settings().with_extension("bak")).unwrap();
    assert_eq!(before, "{ not json");
}

#[test]
fn a_port_that_is_missing_is_used_once_it_is_there() {
    let bench = Bench::new();
    let path = bench.0.join("later").to_str().unwrap().to_string();
    let link = bench.start();
    use_synth(&link, 0, Some(&path));
    use_synth(&link, 1, Some("No Such Synth"));
    until(&link, "complaints", |s| s.ports.troubles.len() == 2);
    assert!(link.state().ports.troubles.contains(&"No Such Synth is not plugged in.".to_string()));
    song(&link, SongCommand::Loop { on: true });
    song(&link, SongCommand::Bars { bars: 1 });
    song(&link, SongCommand::Tempo { bpm: 250 });
    add(&link, vec![note(0, 0, 10, 60), note(1, 0, 10, 60)]);
    song(&link, SongCommand::Play);
    let (_, heard) = bench.synth("later");
    wait(&heard, 4);
    until(&link, "one complaint", |s| s.ports.troubles.len() == 1);
    assert_eq!(link.state().session.playback, Playback::Playing);
}

#[test]
fn a_keyboard_is_heard_and_captured() {
    let bench = Bench::new();
    let ((a, at_a), keys) = (bench.synth("a"), bench.pipe("keys"));
    let link = bench.start();
    link.send(Command::Keyboard { port: Some(keys.clone()) }).unwrap();
    use_synth(&link, 3, Some(&a));
    until(&link, "open ports", |s| s.ports.troubles.is_empty() && s.ports.keyboard.is_some());
    let mut keyboard = open_for_writing(keys.as_ref());
    song(&link, SongCommand::Capture { on: true });
    song(&link, SongCommand::Play);
    let pressed = Instant::now();
    keyboard.write_all(&[0x93, 60, 99]).unwrap();
    wait(&at_a, 1);
    let delay = at_a.lock().unwrap()[0].0 - pressed;
    assert!(delay < Duration::from_millis(20), "{delay:?}");
    thread::sleep(Duration::from_millis(100));
    // Channel 5 has no synthesizer, so it is only captured. Its key is still
    // down, so the song has its release at the place that plays.
    keyboard.write_all(&[0x83, 60, 0, 0x94, 50, 1]).unwrap();
    until(&link, "the strike on channel 5", |s| s.session.song.events().iter().any(|e| e.status == 0x94));
    song(&link, SongCommand::Stop);
    assert_eq!(link.state().session.song.events().len(), 4);
    assert_eq!(wait(&at_a, 2), [[0x93, 60, 99], [0x83, 60, 0]]);
}

/// A keyboard that is chosen again has one reader, which hears all of it.
#[test]
fn a_keyboard_that_is_chosen_again_is_heard_whole() {
    let bench = Bench::new();
    let ((a, at_a), keys) = (bench.synth("a"), bench.pipe("keys"));
    let link = bench.start();
    use_synth(&link, 3, Some(&a));
    let choose = |port: Option<&str>| {
        link.send(Command::Keyboard { port: port.map(Into::into) }).unwrap();
        until(&link, "the keyboard", |s| s.ports.troubles.is_empty() && s.ports.keyboard.as_deref() == port);
        // The ports follow the choice a moment later.
        thread::sleep(Duration::from_millis(50));
    };
    choose(Some(&keys));
    let mut keyboard = open_for_writing(keys.as_ref());
    keyboard.write_all(&[0x93, 60, 99]).unwrap();
    assert_eq!(wait(&at_a, 1), [[0x93, 60, 99]]);
    // The key is still down when the keyboard is taken away.
    choose(None);
    assert_eq!(wait(&at_a, 2)[1], [0x83, 60, 0]);
    choose(Some(&keys));
    let played: Vec<_> = (0..100).flat_map(|i| [[0x93, 20 + i, 50], [0x83, 20 + i, 0]]).collect();
    for message in &played {
        keyboard.write_all(message).unwrap();
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(wait(&at_a, 202)[2..], played);
}

/// A port that was chosen and then not any more still gets the releases it
/// could not take, once it takes them again.
#[test]
fn a_port_that_is_no_longer_chosen_gets_the_releases_it_missed() {
    let bench = Bench::new();
    let ((s, mut at_s), (t, at_t)) = (bench.silent("s"), bench.synth("t"));
    let link = bench.start();
    use_synth(&link, 0, Some(&s));
    until(&link, "open ports", |s| s.ports.troubles.is_empty() && s.ports.synths[0].is_some());
    thread::sleep(Duration::from_millis(50));
    song(&link, SongCommand::Tempo { bpm: 30 });
    add(&link, vec![note(0, 0, 380, 60)]);
    song(&link, SongCommand::Play);
    let mut heard = Vec::new();
    assert_eq!(read(&mut at_s, &mut heard, 3), [0x90, 60, 100]);
    // It takes nothing more for now.
    fill(&mut at_s);
    song(&link, SongCommand::Stop);
    thread::sleep(Duration::from_millis(100));
    use_synth(&link, 0, Some(&t));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(read(&mut at_s, &mut heard, 3), [0x90, 60, 100]);
    assert_eq!(read(&mut at_s, &mut heard, 6), [0x90, 60, 100, 0x80, 60, 0]);
    assert!(at_t.lock().unwrap().is_empty(), "the other port never had the key");
}

/// The song's release of a key that ended when its channel moved does not
/// end that key struck on the keyboard at the new port.
#[test]
fn a_release_the_song_owes_nobody_does_not_end_a_key_on_the_new_port() {
    let bench = Bench::new();
    let ((a, at_a), (b, at_b), keys) = (bench.synth("a"), bench.synth("b"), bench.pipe("keys"));
    let link = bench.start();
    link.send(Command::Keyboard { port: Some(keys.clone()) }).unwrap();
    use_synth(&link, 0, Some(&a));
    until(&link, "open ports", |s| s.ports.troubles.is_empty() && s.ports.keyboard.is_some());
    thread::sleep(Duration::from_millis(50));
    // Its release is due two seconds after it began.
    song(&link, SongCommand::Tempo { bpm: 30 });
    add(&link, vec![note(0, 0, 24, 60)]);
    song(&link, SongCommand::Play);
    assert_eq!(wait(&at_a, 1), [[0x90, 60, 100]]);
    use_synth(&link, 0, Some(&b));
    assert_eq!(wait(&at_a, 2), [[0x90, 60, 100], [0x80, 60, 0]]);
    let mut keyboard = open_for_writing(keys.as_ref());
    keyboard.write_all(&[0x90, 60, 99]).unwrap();
    assert_eq!(wait(&at_b, 1), [[0x90, 60, 99]]);
    thread::sleep(Duration::from_millis(2500));
    assert_eq!(link.state().session.playback, Playback::Playing);
    assert_eq!(wait(&at_b, 1), [[0x90, 60, 99]], "the key is still down");
    assert_eq!(wait(&at_a, 2).len(), 2);
}

/// A pedal is lifted where it was pressed, and nowhere else.
#[test]
fn a_pedal_is_lifted_only_where_it_was_pressed() {
    let bench = Bench::new();
    let ((a, at_a), (b, at_b)) = (bench.synth("a"), bench.synth("b"));
    let link = bench.start();
    use_synth(&link, 0, Some(&a));
    until(&link, "open ports", |s| s.ports.troubles.is_empty() && s.ports.synths[0].is_some());
    thread::sleep(Duration::from_millis(50));
    let song_file = serde_json::json!({ "bars": 4, "bpm": 120, "events": [[0, 0xB0, 64, 127]] });
    let opened = serde_json::from_value(song_file).unwrap();
    song(&link, SongCommand::Open { name: None, song: opened, moves: false, confirmed: true });
    song(&link, SongCommand::Play);
    assert_eq!(wait(&at_a, 1), [[0xB0, 64, 127]]);
    use_synth(&link, 0, Some(&b));
    assert_eq!(wait(&at_a, 2), [[0xB0, 64, 127], [0xB0, 64, 0]]);
    thread::sleep(Duration::from_millis(100));
    assert!(at_b.lock().unwrap().is_empty(), "{:02X?}", at_b.lock().unwrap());
}

/// Fills a port's pipe with what the test leaves out of what it reads.
const FILLER: u8 = 0xF8;

fn fill(end: &mut File) {
    for size in [4096, 1] {
        while end.write(&vec![FILLER; size]).is_ok() {}
    }
}

/// Adds what came to `heard`, without the filler, until it has `count` bytes.
fn read(end: &mut File, heard: &mut Vec<u8>, count: usize) -> Vec<u8> {
    let start = Instant::now();
    loop {
        heard.extend(drain(end).into_iter().filter(|b| *b != FILLER));
        if heard.len() >= count {
            return heard.clone();
        }
        assert!(start.elapsed() < Duration::from_secs(5), "{count} bytes expected, {heard:02X?}");
        thread::sleep(Duration::from_millis(2));
    }
}

fn drain(end: &mut File) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut buffer = [0; 4096];
    while let Ok(n @ 1..) = end.read(&mut buffer) {
        bytes.extend(&buffer[..n]);
    }
    bytes
}

fn open_for_writing(path: &Path) -> File {
    const O_NONBLOCK: i32 = 0o4000;
    let start = Instant::now();
    loop {
        match OpenOptions::new().write(true).custom_flags(O_NONBLOCK).open(path) {
            Ok(file) => return file,
            Err(e) => assert!(start.elapsed() < Duration::from_secs(5), "{e}"),
        }
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn another_program_sees_and_changes_the_song() {
    let bench = Bench::new();
    let link = bench.start();
    let notes: Vec<_> = (0..300).map(|i| note(0, i, 1, 60)).collect();
    add(&link, notes.clone());
    let client = Client::connect(Some(&bench.0.join("runtime")), None).unwrap().unwrap();
    assert_eq!(client.state().session.song, link.state().session.song);
    song(&client, SongCommand::Notes { remove: notes[..299].into(), add: vec![] });
    until(&client, "the change", |s| s.session.song.events().len() == 2);
    assert_eq!(link.state().session.song.events().len(), 2);

    // A whole song fits through the socket.
    let files = SongFiles::at(bench.0.join("songs"));
    let long: Vec<_> = (0..4000).map(|i| note((i % 16) as u8, i / 12, 5, (i % 128) as u8)).collect();
    add(&link, long);
    let long = link.state().session.song.clone();
    files.save("Long", &long, true).unwrap();
    fs::rename(files.folder().join("Long.mid"), files.folder().join("LONG.MID")).unwrap();
    assert_eq!(files.names(), Ok(vec!["LONG".into()]));
    let (opened, _) = files.load("LONG").unwrap();
    assert!(opened.own && opened.changes.is_empty());
    let open =
        SongCommand::Open { name: Some("LONG".into()), song: opened.song, moves: true, confirmed: true };
    song(&client, SongCommand::New { confirmed: true });
    song(&client, open);
    until(&client, "the long song", |s| s.session.song == long && !s.session.unsaved);
    assert!(files.load("none").unwrap_err().contains("none.mid"));
}

#[test]
fn notes_are_on_time() {
    let bench = Bench::new();
    let (a, heard) = bench.synth("a");
    let link = bench.start();
    use_synth(&link, 0, Some(&a));
    song(&link, SongCommand::Bars { bars: 2 });
    song(&link, SongCommand::Tempo { bpm: 137 });
    add(&link, (0..62).map(|i| note(0, i * 3, 2, 60)).collect());
    until(&link, "open ports", |s| s.ports.troubles.is_empty() && s.ports.synths[0].is_some());
    song(&link, SongCommand::Play);
    wait(&heard, 124);
    let heard = heard.lock().unwrap();
    let ons = heard.iter().filter(|(_, m)| m[0] == 0x90).map(|(at, _)| *at);
    let tick = 60.0 / (137.0 * 24.0);
    let first = heard[0].0;
    let mut late: Vec<_> =
        (0..).zip(ons).map(|(i, at)| (at - first).as_secs_f64() - f64::from(i * 3) * tick).collect();
    late.sort_by(f64::total_cmp);
    let spread = |share: usize| late[late.len() * share / 100] * 1e3;
    println!("late by {:.3} ms, median {:.3}, 95% {:.3}", spread(0), spread(50), spread(95));
    // One that is late because the computer is busy does not count, but
    // most of them do.
    assert!(spread(50) - spread(5) < 2.0 && spread(90) - spread(5) < 10.0, "{late:?}");
}
