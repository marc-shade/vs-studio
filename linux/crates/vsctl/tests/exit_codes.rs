//! Runs the real program against the recorder model and checks what its exit
//! code claims.
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
    time::Duration,
};
use vs_engine::{Link as Status, Motion, Value};
use vs_link::{Desk, Link, Options, Target};
use vs_proto::Param;

struct Bench {
    dir: PathBuf,
    recorder: Child,
    link: Option<Link>,
}

impl Bench {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("vsctl-{}-{name}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/recorder_pipe.py");
        let mut recorder = Command::new("python3")
            .args(["-B", script, "--rx"])
            .arg(dir.join("rx"))
            .arg("--tx")
            .arg(dir.join("tx"))
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(recorder.stdout.take().unwrap()).read_line(&mut line).unwrap();
        assert_eq!(line, "ready\n");
        let link = Link::start(Options {
            target: Target::Pipes { rx: dir.join("tx"), tx: dir.join("rx") },
            runtime_dir: Some(dir.join("runtime")),
            settings: None,
            on_change: None,
        });
        let bench = Self { dir, recorder, link: Some(link.unwrap()) };
        assert_eq!(bench.run("status").0, 0);
        bench
    }

    fn run(&self, line: &str) -> (i32, String) {
        let Output { status, stdout, stderr } = Command::new(env!("CARGO_BIN_EXE_vsctl"))
            .args(
                line.split(' ')
                    .map(|word| if line.starts_with("fx") { word.replace('_', " ") } else { word.into() }),
            )
            .env("VS_STUDIO_RUNTIME_DIR", self.dir.join("runtime"))
            .env("VS_STUDIO_DATA_DIR", self.dir.join("data"))
            .output()
            .unwrap();
        (status.code().unwrap(), String::from_utf8([stdout, stderr].concat()).unwrap())
    }

    /// Runs each line and looks at its exit code and at some of its text, or
    /// the same text without padding. An underscore is a space within a word.
    fn check(&self, lines: &[(&str, i32, &str)]) {
        for (line, code, text) in lines {
            let (got, output) = self.run(line);
            assert_eq!(got, *code, "{line}: {output}");
            let plain = output.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "));
            let found = output.contains(text) || plain.into_iter().any(|l| l.contains(text));
            assert!(found, "{line}: {output}");
        }
    }

    fn signal(&self, signal: &str) {
        let pid = self.recorder.id().to_string();
        assert!(Command::new("kill").args([signal, &pid]).status().unwrap().success());
    }
}

impl Drop for Bench {
    fn drop(&mut self) {
        self.link = None;
        self.recorder.kill().unwrap();
        self.recorder.wait().unwrap();
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

#[test]
fn zero_means_that_the_recorder_confirmed_it() {
    Bench::new("confirmed").check(&[
        ("set t1 level 90", 0, "90"),
        ("set t1 level 90", 0, "90"),
        ("set i1 pan 0", 1, "range"),
        ("arm i1", 1, "Only tracks"),
        ("set t3 low-gain 70", 0, "70"),
        ("set i2 fx1-switch post", 0, ""),
        ("set t3 insert2_send -6", 0, ""),
        ("set t3 insert2-send 9", 1, "from -42 dB to +6 dB"),
        ("set t3 bass 1", 2, "not a setting"),
        ("status t3", 0, "low_gain        70"),
        ("status t3", 0, "insert2_send    6     -6 dB"),
        ("status i2", 0, "fx1_switch      2     Post"),
        ("read", 0, ""),
        ("transport play", 0, "playing"),
        ("transport out", 3, "check that REC is off"),
        ("transport stop", 0, "stopped"),
        ("transport zero", 0, "00:00:00.000"),
        ("transport record --yes", 1, "No track is armed"),
        ("arm t3", 0, "ARMED"),
        ("transport record", 1, "This overwrites t3. Add --yes"),
        ("transport record --yes", 3, "record sent"),
        ("transport play", 3, "check that REC is off"),
        ("transport stop", 0, "stopped"),
        ("recall 1", 3, "does not confirm"),
        ("set t3 take 2", 0, "V-Track 2"),
        ("set t3 take 17", 1, "V-Track"),
        ("set i1 take 2", 1, ""),
        ("set t5 bus3 on", 0, "bus3            1     On"),
        ("routes list", 0, ""),
        ("routes save one", 0, "one.syx"),
        ("set t5 bus3 off", 0, ""),
        ("set i10 bus16 on", 0, ""),
        ("routes restore one", 1, "Add --yes"),
        ("routes restore two --yes", 1, "two.syx"),
        ("routes restore one --yes", 0, "all 416"),
        ("status t5", 0, "bus3            1     On"),
        ("status i10", 0, "bus16           0     Off"),
        ("routes list", 0, "Before restore 1\none\n"),
        ("transport play", 0, "playing"),
        ("set t3 take 3", 1, "Stop the recorder first"),
        ("routes restore one --yes", 1, "Stop the recorder first"),
        ("transport stop", 0, "stopped"),
    ]);
}

#[test]
fn effects_are_confirmed_too() {
    Bench::new("effects").check(&[
        ("fx 1", 0, "(effect 0, Reverb)"),
        ("fx 5", 2, "fx1 to fx4"),
        ("fx 1 set reverb:_effect_level 40", 0, "Reverb: Effect Level 40 -100 to 100"),
        ("fx 1 set EQ:_Low_EQ_Gain -12", 0, "EQ: Low EQ Gain -12 -12 to 12"),
        ("fx 1 set EQ:_Low_EQ_Gain -13", 1, "goes from -12 to 12"),
        ("fx 1 set Delay_SW 1", 1, "no field \"Delay SW\""),
        ("fx 1 return 90", 0, "return 90"),
        ("fx 3 insert on", 0, "insert 1 On"),
        ("fx 3 insert-send -6", 0, "-6 dB"),
        ("fx 3 insert-return 5", 1, "dB"),
        ("fx 1 algorithm 14", 1, "Add --yes"),
        ("fx 1 algorithm 14 --yes", 0, "(effect 14, Stereo Phaser)"),
        ("fx 2 algorithm 35 --yes", 1, "only on effect units 1 and 3"),
        ("fx 1 patch 12", 1, "Add --yes"),
        ("fx 1 patch 12 --yes", 3, "does not say which patch"),
        ("fx 1 patch 210 --yes", 1, "no such control"),
        ("effects 35", 0, "Compressor Low Threshold"),
    ]);
}

#[test]
fn stop_goes_out_while_the_recorder_does_not_answer() {
    let bench = Bench::new("stop");
    assert_eq!(bench.run("transport play").0, 0);
    bench.signal("-STOP");
    let link = bench.link.as_ref().unwrap();
    while link.state().link != Status::Silent {
        std::thread::sleep(Duration::from_millis(50));
    }
    let before = link.state().commands;
    let (code, output) = std::thread::scope(|scope| {
        let stop = scope.spawn(|| bench.run("transport stop"));
        std::thread::sleep(Duration::from_millis(1000));
        assert!(link.state().commands > before, "not sent");
        bench.signal("-CONT");
        stop.join().unwrap()
    });
    assert_eq!(code, 0, "{output}");
    assert_eq!(link.state().motion, Motion::Stopped);
}

#[test]
fn a_recorder_that_hangs_confirms_nothing() {
    let lines = ["set t1 level 100", "read", "transport stop", "transport play", "transport record --yes"];
    std::thread::scope(|scope| {
        for (i, line) in lines.into_iter().enumerate() {
            scope.spawn(move || {
                let bench = Bench::new(&format!("hangs-{i}"));
                assert_eq!(bench.run("arm t3").0, 0);
                assert_eq!(
                    bench.link.as_ref().unwrap().state().strips[0][Param::Level],
                    Value::Reported(100)
                );
                bench.signal("-STOP");
                let (code, output) = bench.run(line);
                bench.signal("-CONT");
                assert_eq!(code, 1, "{line}: {output}");
            });
        }
    });
}

#[test]
fn status_now_shows_what_is_known_without_waiting_for_the_recorder() {
    let bench = Bench::new("now");
    assert_eq!(bench.run("set t1 level 90").0, 0);
    let known = |line: &str| {
        let asked = std::time::Instant::now();
        let (code, output) = bench.run(line);
        assert!(asked.elapsed() < Duration::from_secs(5), "{line}: waited {:?}", asked.elapsed());
        assert_eq!(code, 0, "{line}: {output}");
        serde_json::from_str::<vs_engine::State>(&output).unwrap()
    };
    let state = known("--json status --now");
    assert_eq!((state.link, state.strips[0][Param::Level]), (Status::Online, Value::Reported(90)));
    bench.check(&[("status --now", 0, "t1 90"), ("status t1 --now", 2, "cannot be used with")]);
    bench.signal("-STOP");
    let link = bench.link.as_ref().unwrap();
    while link.state().link != Status::Silent {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(known("--json status --now").link, Status::Silent);
    let asked = std::time::Instant::now();
    assert_eq!(bench.run("status --now").0, 0);
    assert!(asked.elapsed() < Duration::from_secs(5), "waited {:?}", asked.elapsed());
    bench.signal("-CONT");
}

/// What the link read before is not the answer to a new question.
#[test]
fn a_name_is_shown_only_as_the_recorder_gives_it_now() {
    let bench = Bench::new("shown");
    bench.check(&[("audio show t1v1", 0, "t1v1")]);
    bench.signal("-STOP");
    let (code, output) = bench.run("audio show t1v1");
    bench.signal("-CONT");
    assert_eq!(code, 1, "{output}");
}

#[test]
fn a_restore_that_ends_in_part_says_so_and_no_mixture_is_saved() {
    let bench = Bench::new("partly");
    bench.check(&[("set t5 bus3 on", 0, ""), ("routes save one", 0, ""), ("set t5 bus3 off", 0, "")]);
    let link = bench.link.as_ref().unwrap();
    let files = vs_link::RouteFiles::at(bench.dir.join("data/routing"));
    let wait = |rows| {
        while link.state().restoring < Some(rows) {
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    std::thread::scope(|scope| {
        let restore = scope.spawn(|| bench.run("routes restore one --yes"));
        wait(4);
        let (code, text) = bench.run("routes save during");
        assert_eq!(code, 0, "{text}");
        assert_eq!(restore.join().unwrap().0, 0);
    });
    assert_eq!(files.load("during"), files.load("one"), "saved only when the restore was done");
    bench.check(&[("set t5 bus3 off", 0, "")]);
    std::thread::scope(|scope| {
        let restore = scope.spawn(|| bench.run("routes restore one --yes"));
        wait(4);
        bench.signal("-STOP");
        let (code, text) = restore.join().unwrap();
        bench.signal("-CONT");
        assert_eq!(code, 1, "{text}");
        assert!(text.contains("only in part") && text.contains("Before restore 1"), "{text}");
    });
}

#[test]
fn audio_is_edited_only_after_a_yes_and_only_at_rest() {
    let bench = Bench::new("audio");
    bench.check(&[
        ("audio show t1v1", 0, "t1v1"),
        ("audio show t17v1", 2, "t1v1 to t16v16"),
        ("audio wave t1v1 0 2 --points 4", 0, "0:00.500"),
        ("audio wave t1v1 2 1", 1, "later than the start"),
        ("audio wave t1v1 0 x", 1, "is not a time"),
        ("audio wave t1v1 0 20000b --points 1", 1, "shorter time or more points"),
        // Ten blocks before the end of what the recorder can hold: three points of three blocks.
        ("audio wave t1v1 268435445b 268435455b --points 4", 0, "nothing reported"),
        ("audio rename t1v1 Solo", 1, "Add --yes"),
        ("audio rename t1v1 Solo --yes", 0, "confirmed the edit"),
        ("audio show t1v1", 0, "\"Solo\""),
        ("audio rename t1v1 Sölo --yes", 1, "plain characters"),
        ("audio copy t1v1 0 2000b t2v1 0:01", 1, "It replaces what t2v1 has"),
        ("audio copy t1v1 0 2000b t2v1 0:01 --yes", 0, "confirmed the edit"),
        ("audio move t1v1 0 2000b t2v1 0:02 --yes", 0, "confirmed the edit"),
        ("audio insert t1v1 0 1 --yes", 0, "confirmed the edit"),
        ("audio cut t1v1 0 1 --yes", 0, "confirmed the edit"),
        ("audio erase t1v1 0 1 --yes", 0, "confirmed the edit"),
        ("audio swap t1v1 t1v1 --yes", 1, "cannot do this"),
        ("audio swap t1v1 t2v1 --yes", 0, "confirmed the edit"),
        ("audio undo --yes", 0, "confirmed the edit"),
        ("audio redo --yes", 0, "confirmed the edit"),
        ("transport play", 0, "playing"),
        ("audio undo --yes", 1, "Stop the recorder first"),
        ("audio wave t1v1 0 1", 1, "Stop the recorder first"),
        ("transport stop", 0, "stopped"),
    ]);
}

#[test]
fn the_song_is_driven_from_the_command_line() {
    let bench = Bench::new("song");
    let songs = bench.dir.join("data/songs");
    let synth = bench.dir.join("synth");
    assert!(Command::new("mkfifo").arg(&synth).status().unwrap().success());
    let synth = synth.to_str().unwrap();
    bench.check(&[
        ("song", 0, "Song without a name"),
        ("song list", 0, ""),
        ("song tempo 137", 0, "137 BPM"),
        ("song tempo 5", 1, "30 to 250 BPM"),
        ("song bars 4", 0, "4 bars"),
        ("song add 2 1.1 C4", 0, "C4 at 1.1.00, 6 ticks, velocity 100"),
        ("song add 2 1.2 E4 12 80", 0, "E4 at 1.2.00, 12 ticks, velocity 80"),
        ("song add 2 5.1 C4", 1, "no room"),
        ("song add 2 1.1 H4", 1, "C-1 to G9"),
        ("song add 2 1.5 C4", 1, "bar, beat and tick"),
        ("song add 17 1.1 C4", 2, "17"),
        ("song notes 2", 0, "E4 at 1.2.00, 12 ticks, velocity 80"),
        ("song notes 2 2", 0, "no notes"),
        ("song notes 3", 0, "no notes"),
        ("song remove 2 1.1 C4", 0, "2 events"),
        ("song remove 2 1.1 C4", 1, "no note"),
        ("song undo", 0, "4 events"),
        ("song redo", 0, "2 events"),
        ("song redo", 1, "nothing to undo or redo"),
        ("song", 0, "not saved"),
        ("song save", 1, "song save NAME"),
        ("song save First", 0, "First.mid"),
        ("song", 0, "Song \"First\""),
        ("song list", 0, "First"),
        ("song tempo 90", 0, "90 BPM"),
        ("song new", 1, "Add --yes"),
        ("song open First", 1, "Add --yes"),
        ("song open First --yes", 0, "137 BPM"),
        ("song open Other", 1, "Other"),
        ("song loop on", 0, "loop on"),
        ("song capture on", 0, "capture on"),
        ("song clock recorder", 0, "clock recorder"),
        ("song clock computer", 0, "clock computer"),
        ("song moves off", 0, "mixer moves off"),
        ("song save", 0, "First.mid"),
    ]);
    assert!(std::fs::read(songs.join("First.moves")).unwrap().starts_with(b"off "));
    bench.check(&[
        ("song new", 0, "Song without a name"),
        // The file of another song is replaced only after a yes.
        ("song save First", 1, "Another song is saved as First. Add --yes to replace it."),
        ("song open First", 0, "137 BPM"),
        ("song new", 0, "Song without a name"),
        ("song save Second", 0, "Second.mid"),
        ("song save First --yes", 0, "First.mid"),
        ("song", 0, "Song \"First\""),
        ("song save", 0, "First.mid"),
        ("song open First.bak", 1, "First.bak"),
        ("song moves off", 0, "mixer moves off"),
        ("song bars 4", 0, "4 bars"),
        ("song tempo 137", 0, "137 BPM"),
        ("song add 2 1.2 E4 12 80", 0, "E4"),
        ("song save", 0, "First.mid"),
        ("song new", 0, "Song without a name"),
        ("song", 0, "mixer moves on"),
        ("song open First", 0, "mixer moves off"),
        ("song locate 2", 0, "At 2.1"),
        ("song locate 9", 1, "4 bars"),
        ("song play", 0, "playing"),
        ("song new", 1, "Stop the song first"),
        ("song stop", 0, "stopped"),
        (&format!("song port 2 {synth}"), 0, &format!("Channel 2  {synth}  1 note")),
        ("song port 2 recorder", 0, "Channel 2  recorder's port  1 note"),
        (&format!("song keyboard {synth}"), 0, &format!("Keyboard  {synth}")),
        ("song keyboard recorder", 0, "Keyboard  recorder's port"),
    ]);
    let (code, output) = bench.run("--json song");
    let state: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!(
        (code, &state["session"]["name"], &state["session"]["song"]["bars"]),
        (0, &"First".into(), &4.into())
    );

    // Without the window nobody keeps the song, and no MIDI port is opened for it.
    let alone = |line: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_vsctl"))
            .args(line.split(' '))
            .env("VS_STUDIO_RUNTIME_DIR", bench.dir.join("nobody"))
            .env("VS_STUDIO_DATA_DIR", bench.dir.join("data"))
            .output()
            .unwrap();
        (output.status.code().unwrap(), String::from_utf8([output.stdout, output.stderr].concat()).unwrap())
    };
    let (code, output) = alone("song tempo 100");
    assert!(code == 1 && output.contains("VS Studio is not open"), "{output}");
    let (code, output) = alone("song list");
    assert!(code == 0 && output.contains("First"), "{output}");
}

#[test]
fn a_locator_is_stored_only_after_a_yes() {
    let bench = Bench::new("store");
    // A stop is reported at once, the place it stopped at with the next reading.
    let place = || {
        let read = || bench.link.as_ref().unwrap().state().position.map(|p| p.blocks);
        loop {
            let before = read();
            std::thread::sleep(Duration::from_millis(450));
            if read() == before {
                return before;
            }
        }
    };
    bench.check(&[("transport play", 0, "playing")]);
    std::thread::sleep(Duration::from_millis(400));
    bench.check(&[("transport stop", 0, "stopped"), ("store 3", 1, "Add --yes"), ("store 9 --yes", 2, "")]);
    let stopped = place();
    assert!(stopped > Some(0), "{stopped:?}");
    bench.check(&[
        ("store 3 --yes", 3, "does not confirm"),
        ("transport zero", 0, "00:00:00.000"),
        ("recall 3", 3, "does not confirm"),
    ]);
    assert_eq!(place(), stopped);
    // The one beside it is as it was.
    bench.check(&[("transport zero", 0, "00:00:00.000"), ("recall 2", 3, "does not confirm")]);
    assert_eq!(place(), Some(0));
}

#[test]
fn the_recorder_its_title_its_clock_and_a_mix() {
    let bench = Bench::new("recorder");
    bench.check(&[
        ("recorder", 0, "Roland VS-1680"),
        ("recorder", 0, "Song Song 001"),
        ("recorder", 0, "Songs on drive 1"),
        ("recorder", 0, "Device ID 17"),
        ("recorder", 0, "MMC mode Slave"),
        ("recorder", 0, "Sync generator MIDIclk"),
        ("recorder rename Scratch2", 1, "Add --yes"),
        ("recorder rename ThirteenChars --yes", 1, "1 to 12"),
        ("recorder rename Scratch2 --yes", 0, "Song Scratch2"),
        ("status", 0, "Scratch2"),
        ("sync mtc", 1, "Add --yes"),
        ("sync mtc --yes", 0, "Sync generator MTC"),
        ("recorder", 0, "Sync generator MTC"),
        ("sync clock --yes", 0, "Sync generator MIDIclk"),
        ("transport play", 0, "playing"),
        ("sync mtc --yes", 1, "Stop the recorder first"),
        ("recorder rename Other --yes", 1, "Stop the recorder first"),
        ("transport stop", 0, "stopped"),
        ("recorder", 0, "Song Scratch2"),
        ("recorder", 0, "Sync generator MIDIclk"),
        ("mix list", 0, ""),
        ("set t1 level 90", 0, "90"),
        ("set t16 pan 20", 0, "20"),
        ("mix save Rough", 0, "mixes/Rough.syx"),
        ("set t1 level 30", 0, "30"),
        ("set t16 pan 100", 0, "100"),
        ("mix restore Rough", 1, "Add --yes"),
        ("mix restore None --yes", 1, "None.syx"),
        ("status t1", 0, "level 30"),
        ("mix restore Rough --yes", 0, "confirmed all 16 levels and pans"),
        ("status t1", 0, "level 90"),
        ("status t16", 0, "pan 20"),
        ("mix list", 0, "Before recall 1"),
        ("mix list", 0, "Rough"),
    ]);
    // The mix from before the recall is kept, in the Atari's format.
    let before = fs::read(bench.dir.join("data/mixes/Before recall 1.syx")).unwrap();
    assert_eq!((before.len(), before[9], before[27 + 9 + 15]), (54, 30, 100));
    // A mix of another recorder is not used.
    let mut other = fs::read(bench.dir.join("data/mixes/Rough.syx")).unwrap();
    other[2] = 0x11;
    other[29] = 0x11;
    fs::write(bench.dir.join("data/mixes/Other.syx"), other).unwrap();
    bench.check(&[
        ("mix restore Other --yes", 1, "saved from a recorder with Device ID 18"),
        ("status t1", 0, "level 90"),
        ("mix list", 0, "Before recall 1"),
    ]);
    assert_eq!(fs::read_dir(bench.dir.join("data/mixes")).unwrap().count(), 3);

    let (code, text) = bench.run("--json recorder");
    let state: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!((code, &state["songs"], &state["song"]), (0, &1.into(), &"Scratch2".into()), "{text}");
}

#[test]
fn song_commands_say_what_the_song_has_and_refuse_what_it_has_not() {
    let bench = Bench::new("song-says");
    bench.check(&[
        ("song bars 4", 0, "4 bars"),
        // The song ends one tick behind where the note begins.
        ("song add 1 4.4.23 C4 6 90", 0, "C4 at 4.4.23, 0 ticks, velocity 90"),
        ("song notes 1", 0, "C4 at 4.4.23, 0 ticks, velocity 90"),
        ("song add 1 2.1 D4 12 70", 0, "D4 at 2.1.00, 12 ticks, velocity 70"),
        ("song notes 1 2", 0, "D4 at 2.1.00"),
        ("song notes 1 1", 0, "no notes in bar 1"),
        ("song add 1 1.4 E4 60 80", 0, "E4 at 1.4.00, 60 ticks, velocity 80"),
        ("song notes 1 0", 1, "The song has 4 bars."),
        ("song notes 1 5", 1, "The song has 4 bars."),
        ("song remove 1 44739243.3.15 C4", 1, "no note C4 that starts at 44739243.3.15"),
        ("song remove 1 5.1 C4", 1, "no note"),
        ("song save Says", 0, "Says.mid"),
    ]);
    // For a program, what is asked for is all that is on the output.
    let out = |line: &str| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_vsctl"))
            .args(line.split(' '))
            .env("VS_STUDIO_RUNTIME_DIR", bench.dir.join("runtime"))
            .env("VS_STUDIO_DATA_DIR", bench.dir.join("data"))
            .output()
            .unwrap();
        assert!(output.status.success(), "{line}");
        let said = String::from_utf8(output.stderr).unwrap();
        (serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap(), said)
    };
    assert_eq!(out("--json song list"), (serde_json::json!(["Says"]), String::new()));
    // A note is listed in the bar it begins in.
    assert!(!bench.run("song notes 1 2").1.contains("E4"));
    let notes = serde_json::json!([
        { "start": 72, "length": 60, "channel": 0, "key": 64, "velocity": 80 },
        { "start": 96, "length": 12, "channel": 0, "key": 62, "velocity": 70 },
        { "start": 383, "length": 0, "channel": 0, "key": 60, "velocity": 90 },
    ]);
    assert_eq!(out("--json song notes 1"), (notes.clone(), String::new()));
    assert_eq!(out("--json song notes 1 2").0, serde_json::json!([notes[1]]));
    assert_eq!(out("--json song notes 2").0, serde_json::json!([]));
    // What is said besides goes where a person reads it.
    bench.check(&[("song remove 1 4.4.23 C4", 0, "4 events"), ("song bars 129", 0, "129 bars")]);
    let (state, said) = out("--json song save Says");
    assert_eq!(state["session"]["name"], "Says");
    assert!(said.contains("Says.mid") && said.contains("up to 128 bars"), "{said}");
    let (state, said) = out("--json song add 1 129.4.23 C4");
    assert_eq!(state["session"]["unsaved"], true);
    assert_eq!(said.trim(), "C4 at 129.4.23, 0 ticks, velocity 100");
}

#[test]
fn the_mixer_is_chosen_and_says_where_its_faders_wait() {
    let bench = Bench::new("surface");
    let path = bench.dir.join("mixer");
    assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
    let mut mixer = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    let path = path.to_str().unwrap();
    bench.check(&[
        ("surface", 0, "No mixer is chosen."),
        ("surface Nothing", 1, "Nothing is not plugged in."),
        ("surface", 0, "Nothing not open"),
        (&format!("surface {path}"), 0, "tracks 1 to 8"),
    ]);
    // BANK RIGHT, then fader 2 to 40. All levels are 100.
    mixer.write_all(&[0x90, 26, 127, 0x80, 26, 127, 0xB0, 23, 40]).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let (code, output) = bench.run("surface");
    let expected = format!("{path}  tracks 9 to 16\nt10 level  at 40, takes over at 100: up\n");
    assert_eq!((code, output), (0, expected));
    let (code, output) = bench.run("--json surface");
    let state: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert_eq!((code, &state["surface"]["bank"]), (0, &1.into()));
    bench.check(&[("surface none", 0, "No mixer is chosen."), ("surface", 0, "No mixer is chosen.")]);
}

/// The mixer from before is still open when another is chosen.
#[test]
fn a_mixer_that_is_not_there_is_never_reported_as_open() {
    let bench = Bench::new("other-mixer");
    let path = bench.dir.join("mixer");
    assert!(Command::new("mkfifo").arg(&path).status().unwrap().success());
    let _mixer = fs::OpenOptions::new().read(true).write(true).open(&path).unwrap();
    for _ in 0..3 {
        let (code, said) = bench.run(&format!("surface {}", path.display()));
        assert!(code == 0 && said.contains("tracks 1 to 8"), "{code} {said}");
        let (code, said) = bench.run("surface Nothing");
        assert!(code != 0 && said.contains("Nothing is not plugged in."), "{code} {said}");
    }
}
