//! The song, its files and the sequencer, also compared with the Atari's.
mod common;
use common::{Bench, DEVICE};
use serde_json::Value as Json;
use std::time::Duration;
use vs_engine::{
    Clock, Command, Event, Note, Opened, Playback, Refusal, Song, SongCommand, SongError, TICKS_PER_BAR,
};
use vs_proto::{Mmc, Param, Strip, mmc};

fn bytes(text: &str) -> Vec<u8> {
    text.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

fn song(b: &mut Bench, command: SongCommand) -> Result<u64, Refusal> {
    b.engine.command(Command::Song(command), b.now)
}

fn open(b: &mut Bench, file: &[u8]) {
    let Opened { song: opened, own, .. } = Song::from_midi(file).unwrap();
    song(b, SongCommand::Open { name: None, song: opened, moves: own, confirmed: true }).unwrap();
}

fn press(b: &mut Bench, action: Mmc) {
    b.engine.command(Command::Transport { action, confirmed: false }, b.now).unwrap();
}

fn messages(b: &Bench) -> Vec<Vec<u8>> {
    b.played.iter().map(|(_, p)| p.message.clone()).collect()
}

/// Runs a script of the Atari harness and returns the saved file.
fn repeat(b: &mut Bench, name: &str, steps: &[Json]) -> Vec<u8> {
    let (mut at, mut clip, mut saved) = ([0u32; 5], None, Vec::new());
    for step in steps {
        let (op, rest) = step.as_str().unwrap().split_once(' ').unwrap_or((step.as_str().unwrap(), ""));
        let numbers = || rest.split(' ').map(|n| n.parse().unwrap()).collect::<Vec<u32>>();
        let state = b.engine.state().session.clone();
        match op {
            "song_load" => {
                let file = bytes(rest);
                assert!(Song::from_midi(&file).unwrap().own, "{name}");
                open(b, &file);
            }
            "song_at" => at = numbers().try_into().unwrap(),
            "song_bar" => at[1] = numbers()[0],
            "song_note" => {
                let [channel, bar, pitch, velocity, length] = at;
                let n = numbers();
                let (start, key) = (bar * TICKS_PER_BAR + n[0] * 6, (pitch + 11 - n[1]) as u8);
                let there = state.song.notes(channel as u8, start, start + 1).into_iter();
                let old = there.filter(|n| n.start == start && n.key == key).take(1).collect::<Vec<_>>();
                let new = Note { start, length, channel: channel as u8, key, velocity: velocity as u8 };
                let add = if old.is_empty() { vec![new] } else { vec![] };
                song(b, SongCommand::Notes { remove: old, add }).unwrap();
            }
            "song_copy" => clip = Some(state.song.copy_bar(at[1] as u16)),
            "song_paste" => {
                let clip = clip.clone().filter(|c| !c.is_empty());
                if let Some(clip) = clip {
                    let done = song(b, SongCommand::Paste { bar: at[1] as u16, clip });
                    assert!(matches!(done, Ok(_) | Err(Refusal::BarInUse)), "{name}: {done:?}");
                }
            }
            "song_set" => {
                let n = numbers();
                let source = if n[0] == 1 { Clock::Recorder } else { Clock::Internal };
                song(b, SongCommand::Clock { source }).unwrap();
                song(b, SongCommand::Loop { on: n[1] == 1 }).unwrap();
                song(b, SongCommand::Capture { on: n[2] == 1 }).unwrap();
            }
            "song_seek" => {
                song(b, SongCommand::Locate { tick: numbers()[0] * TICKS_PER_BAR }).unwrap();
            }
            "song_save" => saved = state.song.to_midi(),
            "key" => press(
                b,
                match rest {
                    "P" => Mmc::Play,
                    "S" => Mmc::Stop,
                    "Z" => Mmc::LocateZero,
                    _ => Mmc::Rewind,
                },
            ),
            "rx" => b.engine.receive(&bytes(rest), b.now),
            "song_tick" => b.run(numbers()[0] * 5),
            "cc" => {
                let n = numbers();
                let (strip, param) = Strip::from_cc(n[0] as u8, n[1] as u8).unwrap();
                b.engine.command(Command::Set { strip, param, value: n[2] as u8 }, b.now).unwrap();
            }
            other => panic!("{name}: {other}"),
        }
    }
    b.run(20);
    saved
}

#[test]
fn songs_are_edited_and_played_as_on_the_atari() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/expected.json");
    let cases: Vec<Json> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let cases = cases.iter().filter(|c| c["name"].as_str().unwrap().starts_with("song "));
    let mut count = 0;
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let mut b = Bench::online();
        let saved = repeat(&mut b, name, case["steps"].as_array().unwrap());
        assert_eq!(saved, bytes(case["file"].as_str().unwrap()), "{name}: the file");
        let sent = case["sent"].as_array().unwrap().iter().map(|m| bytes(m.as_str().unwrap()));
        let is_move = |m: &Vec<u8>| m[0] & 0xF0 == 0xB0 && Strip::from_cc(m[0] & 15, m[1]).is_some();
        let is_transport = |m: &Vec<u8>| m.starts_with(&[0xF0, 0x7F]);
        let (to_recorder, notes): (Vec<_>, Vec<_>) = sent.partition(|m| is_move(m) || is_transport(m));
        assert_eq!(messages(&b), notes, "{name}: notes");
        let ours = b.sent.iter().map(|(_, m)| m.clone()).filter(|m| is_move(m) || is_transport(m));
        let ours: Vec<_> = ours.collect();
        let pressed = |all: &[Vec<u8>]| all.iter().filter(|m| is_transport(m)).cloned().collect::<Vec<_>>();
        assert_eq!(pressed(&ours), pressed(&to_recorder), "{name}: transport");
        // The Atari sends every value on the way, this port the last of those
        // that come due together.
        let last = |all: &[Vec<u8>]| {
            let moves = all.iter().filter(|m| is_move(m));
            // The recorder's pan begins at 1.
            moves
                .map(|m| ((m[0], m[1]), m[2].max(u8::from(m[1] == 10))))
                .collect::<std::collections::BTreeMap<_, _>>()
        };
        assert_eq!(last(&ours), last(&to_recorder), "{name}: mixer");
        count += 1;
    }
    assert_eq!(count, 28);
}

fn note(start: u32, length: u32, key: u8) -> Note {
    Note { start, length, channel: 0, key, velocity: 100 }
}

fn add(b: &mut Bench, notes: &[Note]) {
    song(b, SongCommand::Notes { remove: vec![], add: notes.into() }).unwrap();
}

/// Offs that were sent, minus ons, for every key: 0 when nothing hangs.
fn hanging(b: &Bench) -> Vec<(u8, u8)> {
    let mut down = std::collections::BTreeSet::new();
    for m in messages(b) {
        match m[..] {
            [s @ 0x90..=0x9F, key, 1..=127] => _ = down.insert((s & 15, key)),
            [s @ 0x80..=0x9F, key, _] => _ = down.remove(&(s & 15, key)),
            _ => {}
        }
    }
    down.into_iter().collect()
}

#[test]
fn every_way_to_stop_releases_the_keys() {
    type Stop = (&'static str, fn(&mut Bench));
    let stops: [Stop; 12] = [
        ("stop", |b| press(b, Mmc::Stop)),
        ("rewind", |b| press(b, Mmc::Rewind)),
        ("zero", |b| press(b, Mmc::LocateZero)),
        ("song stop", |b| _ = song(b, SongCommand::Stop).unwrap()),
        ("locate", |b| _ = song(b, SongCommand::Locate { tick: 0 }).unwrap()),
        ("undo", |b| _ = song(b, SongCommand::Undo).unwrap()),
        ("removed", |b| {
            _ = song(b, SongCommand::Notes { remove: vec![note(0, 300, 60)], add: vec![] }).unwrap()
        }),
        ("cleared", |b| _ = song(b, SongCommand::ClearBar { bar: 0 }).unwrap()),
        ("recorder's stop", |b| b.engine.receive(&[0xFC], b.now)),
        ("quit", |b| b.engine.silence()),
        ("end", |b| b.run(8000)),
        ("stands still", |b| {
            b.speed = 2.76;
            b.run(2000);
            assert_eq!(b.engine.state().session.playback, Playback::Playing);
            b.speed = 0.0;
            b.run(1500);
        }),
    ];
    for (name, stop) in stops {
        let mut b = Bench::online();
        add(&mut b, &[note(0, 300, 60), note(0, 380, 127), Note { channel: 15, ..note(3, 380, 0) }]);
        press(&mut b, Mmc::Play);
        b.run(200);
        assert_eq!(hanging(&b).len(), 3, "{name}");
        stop(&mut b);
        b.run(5);
        let left = if name == "removed" || name == "cleared" || name == "undo" { 0 } else { 3 };
        assert_eq!(hanging(&b), [], "{name}");
        if left == 3 {
            assert_eq!(b.engine.state().session.playback, Playback::Stopped, "{name}");
        }
    }
}

#[test]
fn a_song_that_ends_stops_the_recorder_but_never_a_recording() {
    let stop = mmc(DEVICE, Mmc::Stop);
    for recording in [false, true] {
        let mut b = Bench::online();
        song(&mut b, SongCommand::Bars { bars: 1 }).unwrap();
        add(&mut b, &[note(0, 10, 60)]);
        if recording {
            b.arm(1);
            b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        } else {
            press(&mut b, Mmc::Play);
        }
        b.run(1900);
        assert_eq!(b.engine.state().session.playback, Playback::Playing);
        b.run(200);
        let session = &b.engine.state().session;
        assert_eq!((session.playback, session.position), (Playback::Stopped, 0));
        assert_eq!(b.sent.iter().any(|(_, m)| *m == stop), !recording);
        assert_eq!(b.engine.state().record.is_on(), recording);
        assert_eq!(messages(&b), [[0x90, 60, 100], [0x80, 60, 0]]);
    }
}

#[test]
fn a_song_goes_on_without_the_recorder_but_not_without_its_clock() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60), note(96, 10, 61)]);
    press(&mut b, Mmc::Play);
    b.run(100);
    b.engine.lost("unplugged");
    b.run(2500);
    assert_eq!(b.engine.state().session.playback, Playback::Playing);
    assert!(messages(&b).contains(&vec![0x90, 61, 100]));
    assert_eq!(b.engine.state().session.song.events().len(), 4);

    for lost in [true, false] {
        let mut b = Bench::online();
        add(&mut b, &[note(0, 300, 60)]);
        song(&mut b, SongCommand::Clock { source: Clock::Recorder }).unwrap();
        press(&mut b, Mmc::Play);
        assert_eq!(b.engine.state().session.playback, Playback::Waiting);
        b.engine.receive(&[0xFA, 0xF8, 0xF8], b.now);
        b.run(10);
        assert_eq!((b.engine.state().session.position, hanging(&b).len()), (2, 1));
        if lost {
            b.engine.lost("unplugged");
        }
        b.run(1100);
        assert_eq!(hanging(&b), []);
        assert_eq!(b.engine.state().session.playback, Playback::Stopped);
    }
}

#[test]
fn ten_minutes_do_not_drift() {
    let mut b = Bench::new();
    song(&mut b, SongCommand::Bars { bars: 400 }).unwrap();
    song(&mut b, SongCommand::Tempo { bpm: 137 }).unwrap();
    let beats: Vec<_> = (0..1400).map(|i| note(i * 24, 12, 60)).collect();
    add(&mut b, &beats);
    song(&mut b, SongCommand::Play).unwrap();
    let start = b.now;
    assert_eq!(b.engine.played().len(), 1);
    let mut heard = 1;
    while heard < 2800 {
        let due = b.engine.next_due().unwrap();
        // Woken a little late, as on a real computer.
        b.now = due + Duration::from_micros(300);
        b.engine.poll(b.now);
        for played in b.engine.played() {
            let exact = f64::from(heard) * 12.0 * 60.0 / (137.0 * 24.0);
            let late = (due - start).as_secs_f64() - exact;
            assert!(late.abs() < 1e-6, "{heard}: {late}");
            assert_eq!(played.message[0], if heard % 2 == 0 { 0x90 } else { 0x80 });
            heard += 1;
        }
    }
    assert!((b.now - start).as_secs() > 600);
}

#[test]
fn a_tempo_change_and_a_loop_keep_time() {
    let mut b = Bench::new();
    song(&mut b, SongCommand::Bars { bars: 1 }).unwrap();
    song(&mut b, SongCommand::Loop { on: true }).unwrap();
    add(&mut b, &[note(0, 6, 60)]);
    song(&mut b, SongCommand::Play).unwrap();
    let start = b.now;
    b.run(20_500);
    let ons = |b: &Bench| {
        let ons = b.played.iter().filter(|(_, p)| p.message[0] == 0x90);
        ons.map(|(at, _)| (*at - start).as_millis()).collect::<Vec<_>>()
    };
    assert_eq!(ons(&b), [1, 2000, 4000, 6000, 8000, 10000, 12000, 14000, 16000, 18000, 20000]);
    song(&mut b, SongCommand::Tempo { bpm: 240 }).unwrap();
    b.run(1800);
    let last = ons(&b);
    // A quarter of the bar at the old tempo, the rest at the new one.
    assert!((21_250..=21_252).contains(&last[11]), "{last:?}");
    assert!((22_250..=22_252).contains(&last[12]), "{last:?}");
}

#[test]
fn a_computer_that_slept_does_not_play_everything_at_once() {
    let mut b = Bench::new();
    let notes: Vec<_> = (0..16).map(|i| note(i * 24, 12, 60)).collect();
    add(&mut b, &notes);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(600);
    let before = b.played.len();
    b.now += Duration::from_secs(60);
    b.run(10);
    assert!(b.played.len() - before <= 1);
    b.run(1000);
    assert_eq!(b.engine.state().session.playback, Playback::Playing);
    assert!((3..=5).contains(&(b.played.len() - before)));
}

#[test]
fn a_take_is_captured_and_undone_as_one() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Bars { bars: 1 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    press(&mut b, Mmc::Play);
    b.engine.keyboard(&[0x80, 50, 0, 0x93, 64, 90], b.now);
    b.engine.keyboard(&[64, 0], b.now);
    b.run(500);
    // Running status, a level from a pedal, and what a keyboard sends all the time.
    b.engine.keyboard(&[0xB3, 7, 11, 1, 30, 0xFE, 0x93, 65, 80], b.now);
    let level = Command::Set { strip: Strip::Track(2), param: Param::Level, value: 33 };
    b.engine.command(level, b.now).unwrap();
    b.run(1700);
    assert_eq!(b.engine.state().session.song.bars(), 2, "the song grows");
    press(&mut b, Mmc::Stop);
    let events = b.engine.state().session.song.events().to_vec();
    let event = |tick, status, a, b| Event { tick, status, a, b };
    assert_eq!(
        events,
        [
            event(0, 0x93, 64, 90),
            event(1, 0x93, 64, 0),
            event(24, 0xB3, 1, 30),
            event(24, 0x93, 65, 80),
            event(24, 0xB2, 7, 33),
            event(105, 0x83, 65, 0),
        ]
    );
    // The keyboard's own sound goes to a synthesizer only, and nothing of it
    // sounds twice.
    let struck = b.played.iter().filter(|(_, p)| p.message[0] == 0x93 && p.message[2] > 0);
    assert_eq!(struck.map(|(_, p)| p.synth_only && p.from_keyboard).collect::<Vec<_>>(), [true, true]);
    let state = &b.engine.state().session;
    assert!(state.unsaved && state.can_undo);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(b.engine.state().session.song.events(), []);
    song(&mut b, SongCommand::Redo).unwrap();
    assert_eq!(b.engine.state().session.song.events(), events);

    // What was captured moves the mixer when it is played, and is not captured twice.
    song(&mut b, SongCommand::Locate { tick: 0 }).unwrap();
    b.engine.command(Command::Set { strip: Strip::Track(2), param: Param::Level, value: 99 }, b.now).unwrap();
    b.run(500);
    b.sent.clear();
    press(&mut b, Mmc::Play);
    b.run(600);
    press(&mut b, Mmc::Stop);
    assert_eq!(b.engine.state().strip(Strip::Track(2))[Param::Level].get(), Some(33));
    assert!(b.messages().contains(&&[0xB2, 7, 33][..]));
    assert_eq!(b.engine.state().session.song.events(), events);
}

#[test]
fn a_song_of_another_program_leaves_the_recorder_alone() {
    let song_with = |moves| {
        let mut b = Bench::online();
        let events = [(0, 0xB0, 7, 12), (0, 0xC1, 5, 0), (0, 0xB0, 1, 9), (0, 0xC9, 5, 0), (0, 0x90, 60, 1)];
        let text = serde_json::json!({ "bars": 1, "bpm": 120, "events": events });
        let opened: Song = serde_json::from_value(text).unwrap();
        song(&mut b, SongCommand::Open { name: None, song: opened, moves, confirmed: false }).unwrap();
        press(&mut b, Mmc::Play);
        b.run(100);
        let only: Vec<_> = b.played.iter().map(|(_, p)| (p.message.clone(), p.synth_only)).collect();
        (only, b.engine.state().strips[0][Param::Level].get())
    };
    let (program, wheel) = ((vec![0xC1, 5], false), (vec![0xB0, 1, 9], false));
    let rest = [wheel, (vec![0xC9, 5], false), (vec![0x90, 60, 1], false)];
    let (played, level) = song_with(true);
    assert_eq!((&played[0], &played[1..], level), (&program, &rest[..], Some(12)));
    let (played, level) = song_with(false);
    assert_eq!(played[..2], [(vec![0xB0, 7, 12], true), (vec![0xC1, 5], true)]);
    assert_eq!((&played[2..], level), (&rest[..], Some(100)));
}

#[test]
fn a_song_never_arms_a_track() {
    let mut b = Bench::online();
    let (channel, cc) = Strip::Track(4).cc(Param::Status).unwrap();
    let text = serde_json::json!({ "bars": 1, "bpm": 120, "events": [(0, 0xB0 | channel, cc, 64)] });
    let opened: Song = serde_json::from_value(text).unwrap();
    song(&mut b, SongCommand::Open { name: None, song: opened, moves: true, confirmed: false }).unwrap();
    press(&mut b, Mmc::Play);
    b.run(500);
    assert!(!b.sent.iter().any(|(_, m)| m[0] & 0xF0 == 0xB0));
    assert_eq!((b.engine.state().armed(), b.played.len()), (0, 0));
}

#[test]
fn unsaved_changes_are_not_lost_unasked() {
    let mut b = Bench::new();
    add(&mut b, &[note(0, 10, 60)]);
    assert_eq!(song(&mut b, SongCommand::New { confirmed: false }), Err(Refusal::SongUnsaved));
    let revision = b.engine.state().session.revision;
    song(&mut b, SongCommand::Saved { name: "One".into(), revision }).unwrap();
    assert!(!b.engine.state().session.unsaved);
    add(&mut b, &[note(24, 10, 60)]);
    assert!(b.engine.state().session.unsaved);
    song(&mut b, SongCommand::Undo).unwrap();
    assert!(!b.engine.state().session.unsaved, "back at what was saved");
    add(&mut b, &[note(24, 10, 60)]);
    // Changed again while it was written.
    song(&mut b, SongCommand::Saved { name: "One".into(), revision }).unwrap();
    assert!(b.engine.state().session.unsaved);
    song(&mut b, SongCommand::New { confirmed: true }).unwrap();
    let state = &b.engine.state().session;
    assert_eq!(
        (state.song.events().len(), &state.name, state.unsaved, state.can_undo),
        (0, &None, false, false)
    );
}

#[test]
fn notes_are_found_moved_and_cleared() {
    let mut b = Bench::new();
    let (long, short, next) = (note(10, 200, 60), note(96, 5, 62), note(210, 20, 60));
    add(&mut b, &[next, long, short]);
    let now = |b: &Bench| b.engine.state().session.song.notes(0, 0, 400);
    assert_eq!(now(&b), [long, short, next], "the long one ends where the next begins");
    assert_eq!(b.engine.state().session.song.notes(0, 96, 192), [long, short]);
    assert_eq!(b.engine.state().session.song.notes(1, 0, 400), []);
    let moved = Note { key: 61, length: 30, ..long };
    song(&mut b, SongCommand::Notes { remove: vec![long], add: vec![moved] }).unwrap();
    assert_eq!(now(&b), [moved, short, next]);
    let gone = SongCommand::Notes { remove: vec![short, long], add: vec![] };
    assert_eq!(song(&mut b, gone), Err(Refusal::NoSuchNote));
    assert_eq!(now(&b), [moved, short, next], "all or nothing");
    song(&mut b, SongCommand::Notes { remove: vec![moved], add: vec![long] }).unwrap();
    song(&mut b, SongCommand::ClearBar { bar: 1 }).unwrap();
    assert_eq!(now(&b), [note(10, 85, 60), next]);
    assert!(b.engine.state().session.song.is_bar_empty(1));
    assert_eq!(b.engine.state().session.song.events().len(), 4);
    assert_eq!(song(&mut b, SongCommand::Bars { bars: 2 }), Err(Refusal::BarInUse));
    song(&mut b, SongCommand::Bars { bars: 3 }).unwrap();
}

/// A file with one track for each of these, without their end marks.
fn file(format: u8, division: u16, tracks: &[&[u8]]) -> Vec<u8> {
    let [high, low] = division.to_be_bytes();
    let mut out = [b"MThd", &[0, 0, 0, 6, 0, format, 0, tracks.len() as u8, high, low][..]].concat();
    for track in tracks {
        out.extend(b"MTrk");
        out.extend((track.len() as u32 + 4).to_be_bytes());
        out.extend(*track);
        out.extend([0, 0xFF, 0x2F, 0]);
    }
    out
}

#[test]
fn files_of_other_programs_are_read() {
    let tempo: &[u8] = &[0, 0xFF, 0x51, 3, 0x07, 0xA1, 0x20, 0, 0xFF, 0x58, 4, 4, 2, 24, 8];
    let piano: &[u8] = &[0, 0x90, 60, 100, 0x83, 0x60, 60, 0, 0, 0x80, 64, 0];
    // 480 ticks a beat: 20 of them are one of ours.
    let drums: &[u8] = &[20, 0x99, 36, 90, 4, 0x89, 36, 0, 0x8F, 0x00, 0xC9, 7];
    let opened = Song::from_midi(&file(1, 480, &[tempo, piano, drums])).unwrap();
    assert!(!opened.own);
    let events: Vec<_> = opened.song.events().iter().map(|e| (e.tick, e.status, e.a, e.b)).collect();
    let want = [
        (0, 0x90, 60, 100),
        (1, 0x99, 36, 90),
        (2, 0x89, 36, 0),
        (24, 0x90, 60, 0),
        (24, 0x80, 64, 0),
        (97, 0xC9, 7, 0),
    ];
    assert_eq!(events, want);
    assert_eq!((opened.song.bars(), opened.song.bpm()), (2, 120));
    assert_eq!(opened.changes, ["2 of 6 events moved to the nearest of 24 steps in a beat."]);

    let odd: &[u8] = &[
        0, 0xFF, 3, 1, b'A', 0, 0xFF, 0x58, 4, 3, 2, 24, 8, 0, 0xFF, 0x51, 3, 7, 0x80, 0, 24, 0xFF, 0x51, 3,
        8, 0, 0,
    ];
    let opened = Song::from_midi(&file(0, 24, &[odd])).unwrap();
    assert_eq!(opened.changes.len(), 3, "{:?}", opened.changes);
    assert_eq!(opened.song.bpm(), 122);
}

#[test]
fn broken_files_say_why() {
    let good = file(0, 24, &[&[0, 0x90, 60, 1, 24, 60, 0]]);
    assert!(Song::from_midi(&good).is_ok());
    for end in 0..good.len() {
        let why = Song::from_midi(&good[..end]).unwrap_err();
        assert!(matches!(why, SongError::NotMidi | SongError::Damaged), "{end}: {why}");
    }
    // No change of one byte may panic, and what is read can be written.
    for at in 0..good.len() {
        for value in 0..=255 {
            let mut bad = good.clone();
            bad[at] = value;
            if let Ok(opened) = Song::from_midi(&bad) {
                let again = Song::from_midi(&opened.song.to_midi()).unwrap();
                assert!(again.own && again.song == opened.song, "{at} {value}");
            }
        }
    }
    let why =
        |format, division, track: &[u8]| Song::from_midi(&file(format, division, &[track])).unwrap_err();
    assert_eq!(why(2, 24, &[]), SongError::Format(2));
    assert_eq!(why(0, 0xE728, &[]), SongError::Timecode);
    assert_eq!(why(0, 24, &[0, 0xFF, 0x51, 3, 0, 0, 1]), SongError::Tempo);
    assert_eq!(why(0, 24, &[0, 0xFF, 0x51, 3, 0, 0, 0]), SongError::Damaged);
    assert_eq!(why(0, 24, &[0xFF, 0xFF, 0x7F, 0xC0, 1]), SongError::TooLong);
    assert_eq!(why(0, 24, &[0, 60, 1]), SongError::Damaged);
}

#[test]
fn songs_too_big_for_the_atari_are_known() {
    let mut b = Bench::new();
    let verdict = |b: &Bench| b.engine.state().session.song.too_big_for_atari();
    song(&mut b, SongCommand::Bars { bars: 128 }).unwrap();
    let notes: Vec<_> = (0..2048).map(|i| note(i * 6, 5, 60)).collect();
    add(&mut b, &notes);
    assert_eq!(verdict(&b), None);
    add(&mut b, &[note(0, 5, 61)]);
    assert!(verdict(&b).unwrap().contains("4096 events"));
    song(&mut b, SongCommand::Undo).unwrap();
    song(&mut b, SongCommand::Bars { bars: 129 }).unwrap();
    assert!(verdict(&b).unwrap().contains("128 bars"));
}
