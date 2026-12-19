//! The link against the recorder model from `virtual_vs_midi.py`.
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::{OpenOptionsExt, PermissionsExt},
        net::UnixStream,
    },
    path::PathBuf,
    process::{Child, Command as Process, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    thread::sleep,
    time::{Duration, Instant},
};
use vs_engine::{Command, Link as Status, Motion, Note, Refusal, SongCommand, State, Value};
use vs_link::{Client, Desk, Link, LinkError, Options, SendError, Target};
use vs_proto::{Mmc, Param, Strip, TrackStatus};

const T1: Strip = Strip::Track(0);

struct Bench {
    dir: PathBuf,
    recorder: Option<Child>,
}

impl Bench {
    fn new(args: &[&str]) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("vs-link-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut bench = Self { dir, recorder: None };
        bench.switch_on(args);
        bench
    }

    fn switch_on(&mut self, args: &[&str]) {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py");
        let mut child = Process::new("python3")
            .arg("-B")
            .arg(script)
            .arg("--rx")
            .arg(self.dir.join("rx"))
            .arg("--tx")
            .arg(self.dir.join("tx"))
            .args(args)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        self.recorder = Some(child);
    }

    fn switch_off(&mut self) {
        let mut child = self.recorder.take().unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
    }

    fn runtime(&self) -> PathBuf {
        self.dir.join("runtime")
    }

    fn start(&self) -> Result<Link, LinkError> {
        Link::start(Options {
            // The model reads from its rx, so that is where we send.
            target: Target::Pipes { rx: self.dir.join("tx"), tx: self.dir.join("rx") },
            runtime_dir: Some(self.runtime()),
            settings: None,
            on_change: None,
        })
    }

    fn online(&self) -> Link {
        let link = self.start().unwrap();
        until(&link, "all strips", |s| {
            s.link == Status::Online && s.strips.iter().all(|s| s[Param::FaderGroup] != Value::Unknown)
        });
        link
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        if let Some(mut child) = self.recorder.take() {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn until(desk: &dyn Desk, what: &str, check: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !check(&desk.state()) {
        assert!(start.elapsed() < Duration::from_secs(8), "no {what}: {:#?}", desk.state());
        sleep(Duration::from_millis(5));
    }
}

fn level(value: u8) -> Command {
    Command::Set { strip: T1, param: Param::Level, value }
}

fn transport(action: Mmc) -> Command {
    Command::Transport { action, confirmed: false }
}

#[test]
fn reads_the_mixer_and_confirms_changes() {
    let bench = Bench::new(&["--song", "Tape 7"]);
    let link = bench.online();
    let state = link.state();
    assert_eq!(state.song.as_deref(), Some("Tape 7"));
    assert_eq!(state.strip(T1)[Param::Level], Value::Reported(100));
    link.send(level(42)).unwrap();
    assert_eq!(link.state().strip(T1)[Param::Level], Value::Sent(42), "shown at once");
    until(&link, "level", |s| s.strip(T1)[Param::Level] == Value::Reported(42));
    link.send(Command::Track { track: 3, status: TrackStatus::Arm }).unwrap();
    until(&link, "arm", |s| matches!(s.strips[3][Param::Status], Value::Reported(2 | 0x22)));
    link.send(Command::Set { strip: Strip::Input(9), param: Param::Solo, value: 1 }).unwrap();
    until(&link, "solo", |s| s.strips[25][Param::Solo] == Value::Reported(1));
}

#[test]
fn transport_is_followed_by_position() {
    follow_transport("Clock");
}

#[test]
fn transport_is_followed_by_timecode() {
    follow_transport("MTC");
}

fn follow_transport(sync: &str) {
    {
        let bench = Bench::new(&["--sync", sync]);
        let link = bench.online();
        link.send(transport(Mmc::Play)).unwrap();
        until(&link, "two seconds", |s| match sync {
            "MTC" => s.timecode.is_some_and(|t| t.seconds >= 2),
            _ => s.position.is_some_and(|p| (2.0..9.0).contains(&p.seconds())),
        });
        assert_eq!(link.state().motion, Motion::Playing);
        link.send(transport(Mmc::Stop)).unwrap();
        sleep(Duration::from_millis(1500));
        assert_eq!(link.state().motion, Motion::Stopped, "{sync}");
        let stopped = link.state().position;
        link.send(transport(Mmc::LocateZero)).unwrap();
        until(&link, "zero", |s| s.position.is_some_and(|p| p.blocks == 0));
        assert_ne!(stopped, link.state().position);
    }
}

#[test]
fn meters_show_the_playing_track() {
    let path = std::env::temp_dir().join(format!("vs-link-{}.wav", std::process::id()));
    let seconds = 4;
    let samples: Vec<u8> = (0..44_100 * seconds)
        .map(|i| ((f64::from(i) * 0.06).sin() * 16_000.0) as i16 as u16)
        .flat_map(u16::to_le_bytes)
        .collect();
    let size = samples.len() as u32;
    let mut wav = Vec::new();
    for part in [
        &b"RIFF"[..],
        &(36 + size).to_le_bytes(),
        b"WAVEfmt ",
        &16u32.to_le_bytes(),
        &1u16.to_le_bytes(),
        &1u16.to_le_bytes(),
        &44_100u32.to_le_bytes(),
        &88_200u32.to_le_bytes(),
        &2u16.to_le_bytes(),
        &16u16.to_le_bytes(),
        b"data",
        &size.to_le_bytes(),
        &samples,
    ] {
        wav.extend(part);
    }
    fs::write(&path, wav).unwrap();
    let bench = Bench::new(&["--meter-wav", path.to_str().unwrap()]);
    let link = bench.online();
    link.send(Command::Meters { on: true }).unwrap();
    link.send(transport(Mmc::Play)).unwrap();
    until(&link, "signal on track 1", |s| s.strips[0].meter.is_some_and(|m| (30..=54).contains(&m)));
    until(&link, "silence elsewhere", |s| s.strips[20].meter == Some(0));
    link.send(Command::Meters { on: false }).unwrap();
    assert_eq!(link.state().strips[0].meter, None);
    fs::remove_file(path).unwrap();
}

#[test]
fn a_recorder_that_restarts_is_read_again_and_not_changed() {
    let mut bench = Bench::new(&[]);
    let link = bench.online();
    link.send(level(7)).unwrap();
    until(&link, "level", |s| s.strip(T1)[Param::Level] == Value::Reported(7));
    bench.switch_off();
    until(&link, "loss", |s| s.link == Status::Lost);
    assert_eq!(link.state().strip(T1)[Param::Level], Value::Unknown);
    let refused = link.send(level(9));
    assert!(matches!(refused, Err(SendError::Refused(Refusal::NotConnected))), "{refused:?}");
    bench.switch_on(&[]);
    until(&link, "values", |s| s.strip(T1)[Param::Level] != Value::Unknown);
    assert_eq!(link.state().strip(T1)[Param::Level], Value::Reported(100), "the new recorder's own value");
}

#[test]
fn a_second_program_shares_the_recorder_through_the_socket() {
    let bench = Bench::new(&[]);
    let runtime = bench.runtime();
    assert!(Client::connect(Some(&runtime), None).unwrap().is_none(), "nothing runs yet");
    let link = bench.online();
    assert!(matches!(bench.start(), Err(LinkError::InUse)));

    let client = Client::connect(Some(&runtime), None).unwrap().unwrap();
    assert_eq!(client.state().link, Status::Online);
    client.send(level(33)).unwrap();
    until(&client, "confirmed level", |s| s.strip(T1)[Param::Level] == Value::Reported(33));
    until(&link, "the same level", |s| s.strip(T1)[Param::Level] == Value::Reported(33));
    let record = client.send(transport(Mmc::Record));
    assert!(matches!(record, Err(SendError::Refused(Refusal::NeedsConfirmation))), "{record:?}");

    drop(link);
    until(&client, "end", |s| s.link == Status::Lost);
    assert!(matches!(client.send(level(1)), Err(SendError::Disconnected(_))));
    assert!(!runtime.join("control.sock").exists());
    drop(bench.online());
}

#[test]
fn clients_that_left_make_room_for_new_ones() {
    let bench = Bench::new(&[]);
    let link = bench.online();
    // With timecode or meters off and the song stopped, nothing changes.
    for i in 0..60 {
        let client = Client::connect(Some(&bench.runtime()), None);
        assert!(client.is_ok_and(|c| c.is_some()), "connection {i}");
        sleep(Duration::from_millis(40));
    }
    sleep(Duration::from_millis(700));
    let crowd: Vec<_> = (0..16).filter_map(|_| Client::connect(Some(&bench.runtime()), None).ok()).collect();
    assert_eq!(crowd.len(), 8, "two connections each");
    match Client::connect(Some(&bench.runtime()), None) {
        Err(LinkError::Turned(why)) => assert!(why.contains("Too many"), "{why}"),
        other => panic!("{}", other.is_ok()),
    }
    drop(link);
}

#[test]
fn an_owner_that_hangs_is_given_up_in_time() {
    use std::os::unix::net::UnixListener;
    let bench = Bench::new(&[]);
    let runtime = bench.runtime();
    fs::create_dir(&runtime).unwrap();
    let listener = UnixListener::bind(runtime.join("control.sock")).unwrap();
    let start = Instant::now();
    assert!(matches!(Client::connect(Some(&runtime), None), Err(LinkError::Io(..))));
    assert!(start.elapsed() < Duration::from_secs(3));

    // Answers the first question, then only late and with the wrong answers.
    let _ = listener.accept().unwrap();
    let _ = listener.accept().unwrap();
    let owner = std::thread::spawn(move || {
        let (mut watcher, _) = listener.accept().unwrap();
        let (mut commands, _) = listener.accept().unwrap();
        let state = serde_json::json!({ "state": State::default() });
        writeln!(watcher, "{state}").unwrap();
        sleep(Duration::from_millis(2500));
        // The client may be gone, as it should be.
        let _ = writeln!(commands, "{{\"ok\":1}}");
        (watcher, commands)
    });
    let client = Client::connect(Some(&runtime), None).unwrap().unwrap();
    let start = Instant::now();
    for _ in 0..3 {
        assert!(matches!(client.send(level(1)), Err(SendError::Disconnected(_))));
    }
    assert!(start.elapsed() < Duration::from_secs(3), "waits once, not for every command");
    until(&client, "end", |s| s.link == Status::Lost && s.notice.contains("hangs"));
    owner.join().unwrap();
}

#[test]
fn the_socket_is_private_and_survives_bad_input() {
    let bench = Bench::new(&[]);
    let link = bench.online();
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(bench.runtime()), 0o700);
    assert_eq!(mode(bench.runtime().join("control.sock")), 0o600);

    let mut stream = UnixStream::connect(bench.runtime().join("control.sock")).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let mut answers = BufReader::new(stream.try_clone().unwrap());
    let mut ask = |line: &[u8]| {
        stream.write_all(line).unwrap();
        let mut answer = String::new();
        answers.read_line(&mut answer).unwrap();
        answer
    };
    for bad in [
        &b"nonsense\n"[..],
        b"{\"cmd\":\"set\"}\n",
        b"\xFF\xFE\n",
        b"\n",
        b"{\"cmd\":\"set\",\"strip\":\"t17\",\"param\":\"level\",\"value\":1}\n",
    ] {
        assert!(ask(bad).starts_with("{\"error\""), "{:?}", String::from_utf8_lossy(bad));
    }
    let good = b"{\"cmd\":\"set\",\"strip\":\"t1\",\"param\":\"level\",\"value\":12}\n";
    assert!(ask(good).starts_with("{\"ok\":"));
    // The server may close before it has taken the last byte.
    let _ = stream.write_all(&vec![b'x'; (8 << 20) + 1]);
    let mut answer = String::new();
    answers.read_line(&mut answer).unwrap();
    assert!(answer.contains("too long"), "{answer}");
    let mut rest = Vec::new();
    // Data we sent after the limit can turn the close into a reset.
    let _ = answers.read_to_end(&mut rest);
    until(&link, "level", |s| s.strip(T1)[Param::Level] == Value::Reported(12));
}

#[test]
fn a_runtime_folder_open_to_others_is_refused() {
    let bench = Bench::new(&[]);
    fs::create_dir(bench.runtime()).unwrap();
    fs::set_permissions(bench.runtime(), fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(bench.start(), Err(LinkError::Unsafe(_))));
}

/// A link whose messages to the recorder are also seen here.
fn tapped(bench: &Bench) -> (Link, std::sync::mpsc::Receiver<(Instant, Vec<u8>)>) {
    let tap = bench.dir.join("tap");
    assert!(Process::new("mkfifo").arg(&tap).status().unwrap().success());
    let (seen, arrivals) = std::sync::mpsc::channel();
    let (from, to) = (tap.clone(), bench.dir.join("rx"));
    std::thread::spawn(move || {
        let mut from = fs::File::options().read(true).write(true).open(from).unwrap();
        let mut buffer = [0; 4096];
        while let Ok(n) = from.read(&mut buffer) {
            let at = Instant::now();
            // The channel messages among it.
            let mut rest = &buffer[..n];
            while let [status, ..] = *rest {
                let length = match status {
                    0xC0..=0xDF => 2,
                    0x80..=0xEF => 3,
                    _ => 1,
                };
                let (message, after) = rest.split_at(length.min(rest.len()));
                if length > 1 && seen.send((at, message.to_vec())).is_err() {
                    return;
                }
                rest = after;
            }
            // A recorder that is switched off hears nothing.
            let passed = fs::File::options().write(true).custom_flags(0o4000).open(&to);
            let _ = passed.and_then(|mut to| to.write_all(&buffer[..n]));
        }
    });
    sleep(Duration::from_millis(50));
    let link = Link::start(Options {
        target: Target::Pipes { rx: bench.dir.join("tx"), tx: tap },
        runtime_dir: Some(bench.runtime()),
        settings: None,
        on_change: None,
    })
    .unwrap();
    until(&link, "level", |s| s.strip(T1)[Param::Level] != Value::Unknown);
    (link, arrivals)
}

#[test]
fn notes_without_a_synthesizer_go_to_the_recorder() {
    let bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    let note = |start, key| Note { start, length: 80, channel: 4, key, velocity: 9 };
    let add = SongCommand::Notes { remove: vec![], add: vec![note(0, 60), note(48, 61)] };
    link.send(Command::Song(add)).unwrap();
    link.send(transport(Mmc::Play)).unwrap();
    let next = || arrivals.recv_timeout(Duration::from_secs(3)).unwrap().1;
    assert_eq!([next(), next()], [[0x94, 60, 9], [0x94, 61, 9]]);
    assert_eq!(link.state().motion, Motion::Playing);
    // Another port is chosen for the channel while both sound.
    link.send(Command::Synth { channel: 4, port: Some("No Such Synth".into()) }).unwrap();
    assert_eq!([next(), next()], [[0x84, 60, 0], [0x84, 61, 0]]);
    drop(link);
    assert!(arrivals.try_recv().is_err());
}

/// Nothing but the end of a sounding note goes to a port whose recorder
/// has stopped answering.
#[test]
fn a_note_ends_at_a_recorder_that_went_silent() {
    let bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    link.send(Command::Song(SongCommand::Tempo { bpm: 30 })).unwrap();
    let note = |start, key| Note { start, length: 380 - start, channel: 4, key, velocity: 9 };
    let add = SongCommand::Notes { remove: vec![], add: vec![note(0, 60), note(1, 61)] };
    link.send(Command::Song(add)).unwrap();
    link.send(Command::Song(SongCommand::Play)).unwrap();
    let next = || loop {
        let (_, message) = arrivals.recv_timeout(Duration::from_secs(3)).unwrap();
        if message[0] & 0xEF == 0x84 {
            return message;
        }
    };
    assert_eq!([next(), next()], [[0x94, 60, 9], [0x94, 61, 9]]);
    let pid = bench.recorder.as_ref().unwrap().id().to_string();
    assert!(Process::new("kill").args(["-STOP", &pid]).status().unwrap().success());
    until(&link, "silence", |s| s.link != Status::Online);
    link.send(Command::Song(SongCommand::Notes { remove: vec![], add: vec![note(200, 70)] })).unwrap();
    link.send(Command::Song(SongCommand::Stop)).unwrap();
    assert_eq!([next(), next()], [[0x84, 60, 0], [0x84, 61, 0]]);
    link.send(Command::Song(SongCommand::Locate { tick: 200 })).unwrap();
    link.send(Command::Song(SongCommand::Play)).unwrap();
    sleep(Duration::from_millis(300));
    assert!(arrivals.try_iter().all(|(_, m)| m[0] & 0xEF != 0x84), "no new note for an unknown device");
}

/// What only a synthesizer understands, and what ends nothing, stays away
/// from the recorder.
#[test]
fn the_recorder_gets_no_patch_changes_and_no_stray_releases() {
    let bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    let events = [[0, 0xC0, 5, 0], [0, 0x84, 70, 0], [1, 0x94, 60, 9], [2, 0x84, 60, 0]];
    let song =
        serde_json::from_value(serde_json::json!({ "bars": 1, "bpm": 250, "events": events })).unwrap();
    let open = SongCommand::Open { name: None, song, moves: false, confirmed: true };
    link.send(Command::Song(open)).unwrap();
    link.send(Command::Song(SongCommand::Play)).unwrap();
    until(&link, "the end", |s| s.session.position > 2);
    sleep(Duration::from_millis(50));
    let heard: Vec<_> =
        arrivals.try_iter().map(|(_, m)| m).filter(|m| m[0] & 15 == 4 || m[0] == 0xC0).collect();
    assert_eq!(heard, [vec![0x94, 60, 9], vec![0x84, 60, 0]]);
}

/// Program and bank changes are for synthesizers on every channel. At the
/// recorder they could load a scene or an effect.
#[test]
fn the_recorder_gets_no_program_or_bank_change_on_any_channel() {
    let bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    let mut events = vec![[1, 0x94, 60, 9], [2, 0x84, 60, 0]];
    for channel in [0, 4, 9, 15] {
        events.extend([[0, 0xB0 | channel, 0, 1], [0, 0xB0 | channel, 32, 2], [0, 0xC0 | channel, 5, 0]]);
    }
    events.sort_by_key(|event| event[0]);
    let song =
        serde_json::from_value(serde_json::json!({ "bars": 1, "bpm": 250, "events": events })).unwrap();
    let open = SongCommand::Open { name: None, song, moves: false, confirmed: true };
    link.send(Command::Song(open)).unwrap();
    link.send(Command::Song(SongCommand::Play)).unwrap();
    until(&link, "the end", |s| s.session.position > 2);
    sleep(Duration::from_millis(50));
    let sound = |m: &Vec<u8>| match m[..] {
        [0xC0..=0xCF, ..] | [0xB0..=0xBF, 0 | 32, _] => true,
        [status, ..] => status & 15 == 4,
        [] => false,
    };
    let heard: Vec<_> = arrivals.try_iter().map(|(_, m)| m).filter(sound).collect();
    assert_eq!(heard, [vec![0x94, 60, 9], vec![0x84, 60, 0]]);
}

/// A keyboard with a port of its own can also be heard through the recorder.
#[test]
fn notes_from_the_recorders_port_are_taken_only_without_a_keyboard_port() {
    for apart in [false, true] {
        let bench = Bench::new(&[]);
        let link = bench.online();
        let keys = bench.dir.join("keys");
        assert!(Process::new("mkfifo").arg(&keys).status().unwrap().success());
        if apart {
            let port = Some(keys.to_str().unwrap().to_owned());
            link.send(Command::Keyboard { port: port.clone() }).unwrap();
            until(&link, "the keyboard", |s| s.ports.keyboard == port && s.ports.troubles.is_empty());
            // The ports follow the choice a moment later.
            sleep(Duration::from_millis(100));
        }
        link.send(Command::Song(SongCommand::Capture { on: true })).unwrap();
        link.send(Command::Song(SongCommand::Play)).unwrap();
        // As if the recorder passed them on.
        let mut from_recorder = fs::File::options().write(true).open(bench.dir.join("tx")).unwrap();
        from_recorder.write_all(&[0x94, 60, 9, 0x84, 60, 0]).unwrap();
        sleep(Duration::from_millis(200));
        link.send(Command::Song(SongCommand::Stop)).unwrap();
        assert_eq!(link.state().session.song.events().len(), if apart { 0 } else { 2 }, "{apart}");
    }
}

/// The cable was out when the note ended.
#[test]
fn a_recorder_that_comes_back_gets_the_releases_it_missed() {
    let mut bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    link.send(Command::Song(SongCommand::Tempo { bpm: 30 })).unwrap();
    let note = Note { start: 0, length: 12, channel: 4, key: 60, velocity: 9 };
    link.send(Command::Song(SongCommand::Notes { remove: vec![], add: vec![note] })).unwrap();
    link.send(Command::Song(SongCommand::Play)).unwrap();
    let next = || loop {
        let (_, message) = arrivals.recv_timeout(Duration::from_secs(5)).unwrap();
        if message[0] & 0xEF == 0x84 {
            return message;
        }
    };
    assert_eq!(next(), [0x94, 60, 9]);
    bench.switch_off();
    until(&link, "the loss", |s| s.link == Status::Lost);
    // The note ends a second after it began, while nobody is there.
    sleep(Duration::from_millis(1500));
    assert!(arrivals.try_iter().all(|(_, m)| m[0] & 0xEF != 0x84));
    bench.switch_on(&[]);
    assert_eq!(next(), [0x84, 60, 0]);
    until(&link, "the recorder", |s| s.link == Status::Online);
    assert!(arrivals.try_iter().all(|(_, m)| m[0] & 0xEF != 0x84), "once");
}

#[test]
fn a_fader_move_leaves_within_ten_milliseconds() {
    let bench = Bench::new(&[]);
    let (link, arrivals) = tapped(&bench);
    let mut delays: Vec<_> = (0..50)
        .map(|value| {
            sleep(Duration::from_millis(20));
            let start = Instant::now();
            link.send(level(value)).unwrap();
            let (at, sent) = arrivals.recv_timeout(Duration::from_secs(1)).unwrap();
            assert_eq!(sent, [0xB0, 7, value]);
            at - start
        })
        .collect();
    delays.sort();
    println!("median {:?}, slowest {:?}", delays[25], delays[49]);
    // The slowest one also depends on what else the computer does.
    assert!(delays[45] < Duration::from_millis(10), "{delays:?}");
}

/// A pipe with both ends open here, so that it does not end between writers.
fn pipe(bench: &Bench, name: &str) -> (String, fs::File) {
    let path = bench.dir.join(name);
    assert!(Process::new("mkfifo").arg(&path).status().unwrap().success());
    let end = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    (path.to_str().unwrap().into(), end)
}

#[test]
fn a_mixer_on_a_port_of_its_own_moves_the_recorders_faders() {
    let bench = Bench::new(&[]);
    let link = bench.online();
    let (path, mut mixer) = pipe(&bench, "mixer");
    link.send(Command::Surface { port: Some(path.clone()) }).unwrap();
    until(&link, "the mixer", |s| s.surface.open);
    assert_eq!(link.state().ports.surface, Some(path));
    // Fader 1 from below to just under the level, which is 100, and over it.
    mixer.write_all(&[0xB0, 19, 90, 0xB0, 19, 99]).unwrap();
    until(&link, "its place", |s| s.waiting(T1, Param::Level) == Some(99));
    assert_eq!(link.state().strip(T1)[Param::Level], Value::Reported(100));
    mixer.write_all(&[0xB0, 19, 102, 0x90, 1, 127, 0x80, 1, 127]).unwrap();
    until(&link, "the level", |s| s.strip(T1)[Param::Level] == Value::Reported(102));
    until(&link, "the mute", |s| s.strip(T1).muted(T1) == Value::Reported(true));
    // Given up, it moves nothing any more.
    link.send(Command::Surface { port: None }).unwrap();
    until(&link, "no mixer", |s| !s.surface.open);
    mixer.write_all(&[0xB0, 19, 102, 0xB0, 19, 20]).unwrap();
    sleep(Duration::from_millis(300));
    assert_eq!(link.state().strip(T1)[Param::Level], Value::Reported(102));
}
