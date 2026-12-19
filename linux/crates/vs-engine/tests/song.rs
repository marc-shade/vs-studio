//! The song, its files and the sequencer, also compared with the Atari's.
mod common;
use common::{Bench, DEVICE};
use serde_json::Value as Json;
use std::time::Duration;
use vs_engine::{
    Clock, Command, Event, MAX_EVENTS, Motion, Note, Opened, Playback, Refusal, Song, SongCommand, SongError,
    TICKS_PER_BAR,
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

/// Presses a transport button here. The recorder does what it says.
fn press(b: &mut Bench, action: Mmc) {
    b.engine.command(Command::Transport { action, confirmed: false }, b.now).unwrap();
    match action {
        Mmc::Play => b.speed = PLAYS,
        Mmc::Stop | Mmc::Rewind | Mmc::LocateZero => b.speed = 0.0,
        _ => {}
    }
}

/// Blocks in a millisecond at 44.1 kHz.
const PLAYS: f64 = 2.76;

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
            "song_copy" => clip = Some(state.song.copy_bar(at[1] as u16, state.moves)),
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
        let file = bytes(case["file"].as_str().unwrap());
        let first = saved.iter().zip(&file).position(|(a, b)| a != b).unwrap_or(saved.len().min(file.len()));
        let near = |all: &[u8]| format!("{:02X?}", &all[first.saturating_sub(12)..all.len().min(first + 12)]);
        assert!(
            saved == file,
            "{name}: the file differs at {first}\n{}\n{}\n{:?}",
            near(&saved),
            near(&file),
            case["steps"]
        );
        let sent = case["sent"].as_array().unwrap().iter().map(|m| bytes(m.as_str().unwrap()));
        let is_move = |m: &Vec<u8>| m[0] & 0xF0 == 0xB0 && Strip::from_cc(m[0] & 15, m[1]).is_some();
        let is_transport = |m: &Vec<u8>| m.starts_with(&[0xF0, 0x7F]);
        let (to_recorder, notes): (Vec<_>, Vec<_>) = sent.partition(|m| is_move(m) || is_transport(m));
        // When a song stops, the Atari leaves a sustain pedal down, and a key
        // that was struck twice and released once. This port ends both.
        let mut theirs = notes.iter().peekable();
        let ours = messages(&b).into_iter().filter(|m| {
            let same = theirs.next_if_eq(&m).is_some();
            same || !matches!(m[..], [0xB0..=0xBF, 64, 0] | [0x80..=0x8F, _, 0])
        });
        let ours: Vec<_> = ours.collect();
        let first = ours.iter().zip(&notes).position(|(a, b)| a != b).unwrap_or(ours.len().min(notes.len()));
        let near =
            |all: &[Vec<u8>]| format!("{:02X?}", &all[first.saturating_sub(6)..all.len().min(first + 6)]);
        assert!(
            ours == notes,
            "{name}: notes differ at {first} of {} and {}\n{}\n{}",
            ours.len(),
            notes.len(),
            near(&ours),
            near(&notes)
        );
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

/// The keys with more strikes than releases, and the pedals that are down.
fn hanging(b: &Bench) -> Vec<(u8, u8)> {
    let mut down = std::collections::BTreeMap::new();
    for m in messages(b) {
        match m[..] {
            [s @ 0x90..=0x9F, key, 1..=127] => *down.entry((s & 15, key)).or_insert(0) += 1,
            [s @ 0x80..=0x9F, key, _] => *down.entry((s & 15, key)).or_insert(0) -= 1,
            [s @ 0xB0..=0xBF, 64, value] => _ = down.insert((s & 15, 255), i32::from(value >= 64)),
            _ => {}
        }
    }
    assert!(down.values().all(|strikes| *strikes >= 0), "{down:?}");
    down.into_iter().filter(|(_, strikes)| *strikes > 0).map(|(key, _)| key).collect()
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
        // A change of the song ends the notes that it took away, and no others.
        let (left, plays) = match name {
            "removed" => (vec![(0, 127), (15, 0)], Playback::Playing),
            "cleared" | "undo" => (vec![], Playback::Playing),
            _ => (vec![], Playback::Stopped),
        };
        assert_eq!((hanging(&b), b.engine.state().session.playback), (left, plays), "{name}");
        song(&mut b, SongCommand::Stop).unwrap();
        b.run(5);
        assert_eq!(hanging(&b), [], "{name}");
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
            b.speed = PLAYS;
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
    // What would load a sound is never for the recorder.
    let (program, wheel) = ((vec![0xC1, 5], true), (vec![0xB0, 1, 9], false));
    let rest = [wheel, (vec![0xC9, 5], true), (vec![0x90, 60, 1], false)];
    let (played, level) = song_with(true);
    assert_eq!((&played[0], &played[1..], level), (&program, &rest[..], Some(12)));
    let (played, level) = song_with(false);
    assert_eq!(played[..2], [(vec![0xB0, 7, 12], true), (vec![0xC1, 5], true)]);
    assert_eq!((&played[2..], level), (&rest[..], Some(100)));
}

/// Opens a song from its events: tick, status and two data bytes each.
fn opened(b: &mut Bench, bars: u16, events: &[(u32, u8, u8, u8)], moves: bool) {
    let text = serde_json::json!({ "bars": bars, "bpm": 120, "events": events });
    let opened: Song = serde_json::from_value(text).unwrap();
    song(b, SongCommand::Open { name: None, song: opened, moves, confirmed: true }).unwrap();
}

/// The recorder loads an effect patch at a program change on its first four
/// channels, with the bank from controllers 0 and 32. On the other channels
/// they are for synthesizers too.
#[test]
fn a_song_never_loads_an_effect_patch() {
    for moves in [true, false] {
        let mut b = Bench::online();
        let events = [
            (0, 0xB0, 0, 0),
            (0, 0xB0, 32, 3),
            (0, 0xC1, 5, 0),
            (0, 0xC4, 5, 0),
            (0, 0xB4, 0, 1),
            (0, 0xBF, 32, 2),
            (0, 0xCF, 7, 0),
        ];
        opened(&mut b, 1, &events, moves);
        press(&mut b, Mmc::Play);
        b.run(100);
        let played: Vec<_> = b.played.iter().map(|(_, p)| (p.message.clone(), p.synth_only)).collect();
        let expected = [
            (vec![0xB0, 0, 0], true),
            (vec![0xB0, 32, 3], true),
            (vec![0xC1, 5], true),
            (vec![0xC4, 5], true),
            (vec![0xB4, 0, 1], true),
            (vec![0xBF, 32, 2], true),
            (vec![0xCF, 7], true),
        ];
        assert_eq!(played, expected, "moves {moves}");
        assert!(b.sent.iter().all(|(_, m)| m[0] == 0xF0), "{:02X?}", b.sent);
    }
}

#[test]
fn a_key_released_in_a_full_song_still_ends() {
    let mut b = Bench::online();
    let events: Vec<_> = (0..MAX_EVENTS - 2).map(|_| (0, 0xB0, 1, 64)).collect();
    opened(&mut b, 4, &events, false);
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.engine.keyboard(&[0x90, 60, 100], b.now);
    b.run(50);
    b.engine.keyboard(&[0x80, 60, 0], b.now);
    let session = &b.engine.state().session;
    let keys: Vec<_> = session.song.events().iter().filter_map(|e| e.key()).collect();
    assert_eq!((keys, session.song.events().len()), (vec![(60, 100), (60, 0)], MAX_EVENTS));
    // And nothing more goes in.
    b.engine.keyboard(&[0x90, 62, 100, 0x80, 62, 0], b.now);
    let session = &b.engine.state().session;
    assert_eq!((session.song.events().len(), session.capture), (MAX_EVENTS, false));
}

#[test]
fn undoing_a_take_that_made_the_song_longer_keeps_time() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Bars { bars: 1 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.run(3000);
    assert_eq!((b.engine.state().session.song.bars(), b.engine.state().session.position), (2, 144));
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!((b.engine.state().session.song.bars(), b.engine.state().session.position), (1, 95));
    b.run(1);
    assert_eq!(b.engine.state().session.position, 95);
    // A tick takes 20.8 ms.
    b.run(104);
    assert_eq!(b.engine.state().session.position, 100);
}

#[test]
fn what_is_played_and_moved_is_captured_at_the_tick_that_sounds() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Tempo { bpm: 240 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    // A tick takes 10.4 ms, and nothing asked the engine in between.
    b.now += Duration::from_millis(18);
    b.engine.keyboard(&[0x90, 60, 100], b.now);
    b.now += Duration::from_millis(18);
    let level = Command::Set { strip: Strip::Track(0), param: Param::Level, value: 90 };
    b.engine.command(level, b.now).unwrap();
    b.now += Duration::from_millis(18);
    b.engine.receive(&[0xB1, 7, 80], b.now);
    let ticks: Vec<_> = b.engine.state().session.song.events().iter().map(|e| (e.tick, e.status)).collect();
    // The key is still down, so its release goes along with the place that plays.
    assert_eq!(ticks, [(1, 0x90), (3, 0xB0), (5, 0x80), (5, 0xB1)]);
}

#[test]
fn a_short_stroke_is_not_played_again_and_does_not_end_the_next_one() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Tempo { bpm: 60 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    // Struck, released and struck again within one tick of 41.7 ms.
    b.engine.keyboard(&[0x90, 60, 100, 0x80, 60, 0, 0x90, 60, 90], b.now);
    b.run(1);
    b.played.clear();
    b.run(99);
    assert_eq!(messages(&b), [[0; 0]; 0], "the keyboard sounded them already");
    b.engine.keyboard(&[0x80, 60, 0], b.now);
    song(&mut b, SongCommand::Stop).unwrap();
    let notes = b.engine.state().session.song.notes(0, 0, 96);
    let stroke = |start, velocity| Note { start, length: 1, channel: 0, key: 60, velocity };
    assert_eq!(notes, [stroke(0, 100), stroke(1, 90)]);
    // The song plays both the next time.
    song(&mut b, SongCommand::Capture { on: false }).unwrap();
    song(&mut b, SongCommand::Locate { tick: 0 }).unwrap();
    // The keyboard's own release went to the synthesizer before.
    b.run(1);
    b.played.clear();
    song(&mut b, SongCommand::Play).unwrap();
    b.run(100);
    assert_eq!(messages(&b), [[0x90, 60, 100], [0x80, 60, 0], [0x90, 60, 90], [0x80, 60, 0]]);
}

#[test]
fn a_key_held_when_the_keyboard_goes_is_released() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.engine.keyboard(&[0x90, 60, 100, 0x91, 62, 90, 0x90, 64, 80, 0x80, 64, 0], b.now);
    b.run(100);
    b.played.clear();
    b.engine.command(Command::Keyboard { port: Some("another one".into()) }, b.now).unwrap();
    b.run(1);
    let released: Vec<_> = b.played.iter().map(|(_, p)| (p.message.clone(), p.synth_only)).collect();
    assert_eq!(released, [(vec![0x80, 60, 0], true), (vec![0x81, 62, 0], true)]);
    // In the song they end too.
    assert_eq!(b.engine.state().session.song.notes(0, 0, 96).iter().map(|n| n.length).max(), Some(4));
    assert_eq!(b.engine.state().session.song.notes(1, 0, 96)[0].length, 4);
    // Unplugged, with nothing held.
    b.played.clear();
    b.engine.keyboard(&[0x90, 65, 100], b.now);
    b.engine.keyboard_gone(b.now);
    b.engine.keyboard_gone(b.now);
    b.run(1);
    assert_eq!(messages(&b), [[0x90, 65, 100], [0x80, 65, 0]]);
}

#[test]
fn a_save_that_ends_late_does_not_name_another_song() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 10, 60)]);
    let old = b.engine.state().session.revision;
    song(&mut b, SongCommand::New { confirmed: true }).unwrap();
    song(&mut b, SongCommand::Saved { name: "First".into(), revision: old }).unwrap();
    let session = &b.engine.state().session;
    assert_eq!((&session.name, session.unsaved, &*session.notice), (&None, false, "New song."));
    // A change made while the file was written is not in it.
    add(&mut b, &[note(0, 10, 60)]);
    let written = b.engine.state().session.revision;
    add(&mut b, &[note(20, 10, 62)]);
    song(&mut b, SongCommand::Saved { name: "Second".into(), revision: written }).unwrap();
    let session = &b.engine.state().session;
    assert_eq!((session.name.as_deref(), session.unsaved), (Some("Second"), true));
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
                // Nothing of the file is left out without a word.
                let all = opened.song.events().len() >= 2 || !opened.changes.is_empty();
                assert!(all, "{at} {value}: {:02X?} {:?}", bad, opened.song.events());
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

fn keys(b: &mut Bench, bytes: &[u8]) {
    b.engine.keyboard(bytes, b.now);
}

fn events(b: &Bench) -> Vec<(u32, u8, u8, u8)> {
    b.engine.state().session.song.events().iter().map(|e| (e.tick, e.status, e.a, e.b)).collect()
}

#[test]
fn every_strike_is_released_and_the_pedal_is_lifted() {
    let mut b = Bench::online();
    let all = [(0, 0xB0, 64, 127), (0, 0x90, 60, 100), (2, 0x90, 60, 90), (3, 0x91, 61, 1), (3, 0x81, 61, 0)];
    opened(&mut b, 2, &all, false);
    song(&mut b, SongCommand::Loop { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.run(100);
    assert_eq!(hanging(&b), [(0, 60), (0, 255)]);
    b.played.clear();
    song(&mut b, SongCommand::Stop).unwrap();
    b.run(1);
    assert_eq!(messages(&b), [[0x80, 60, 0], [0x80, 60, 0], [0xB0, 64, 0]]);
    // The same before the song begins again.
    song(&mut b, SongCommand::Bars { bars: 1 }).unwrap();
    song(&mut b, SongCommand::Locate { tick: 90 }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.played.clear();
    b.run(400);
    let starts = [[0xB0, 64, 127], [0x90, 60, 100], [0x90, 60, 90], [0x91, 61, 1], [0x81, 61, 0]];
    assert_eq!(messages(&b)[..5], starts, "nothing sounded yet");
    song(&mut b, SongCommand::Locate { tick: 90 }).unwrap();
    b.played.clear();
    b.run(400);
    assert_eq!(messages(&b)[..3], [[0x80, 60, 0], [0x80, 60, 0], [0xB0, 64, 0]], "before it begins again");
}

#[test]
fn a_recorder_that_stops_by_itself_ends_the_song() {
    // With MTC, which ends without a word.
    let mut b = Bench::online();
    add(&mut b, &[note(0, 380, 60)]);
    press(&mut b, Mmc::Play);
    for frame in 0..80 {
        b.engine.receive(&[0xF1, (frame % 8) << 4], b.now);
        b.run(8);
    }
    assert_eq!((b.engine.state().session.playback, hanging(&b)), (Playback::Playing, vec![(0, 60)]));
    b.speed = 0.0;
    b.run(1200);
    assert_eq!((b.engine.state().session.playback, hanging(&b)), (Playback::Stopped, vec![]));
    assert_eq!(b.engine.state().motion, Motion::Stopped);

    // It never started.
    let mut b = Bench::online();
    add(&mut b, &[note(0, 380, 60)]);
    b.engine.command(Command::Transport { action: Mmc::Play, confirmed: false }, b.now).unwrap();
    b.run(700);
    assert_eq!(b.engine.state().session.playback, Playback::Playing, "it gets time to start");
    b.run(1300);
    assert_eq!((b.engine.state().session.playback, hanging(&b)), (Playback::Stopped, vec![]));
}

#[test]
fn a_take_is_undone_with_whole_notes() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.run(50);
    keys(&mut b, &[0x90, 60, 90]);
    b.run(100);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(events(&b), []);
    song(&mut b, SongCommand::Redo).unwrap();
    b.run(100);
    keys(&mut b, &[0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(2, 0x90, 60, 90), (7, 0x80, 60, 0)]);

    // A change of another kind in the middle of a note leaves it its length.
    // What the key held after the change is undone first, as what was played
    // after it, and every step has whole notes.
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(100);
    song(&mut b, SongCommand::Tempo { bpm: 119 }).unwrap();
    b.run(100);
    keys(&mut b, &[0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    let state = |b: &Bench| (events(b), b.engine.state().session.song.bpm());
    let whole = vec![(0, 0x90, 60, 90), (9, 0x80, 60, 0)];
    let at_change = vec![(0, 0x90, 60, 90), (4, 0x80, 60, 0)];
    assert_eq!(state(&b), (whole, 119));
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(state(&b), (at_change.clone(), 119));
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(state(&b), (at_change, 120));
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(events(&b), []);
}

#[test]
fn a_change_of_the_song_ends_only_the_notes_it_took_away() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60), note(0, 300, 62)]);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(50);
    let struck = messages(&b).len();
    let since = |b: &Bench| messages(b)[struck..].to_vec();
    add(&mut b, &[note(250, 10, 64)]);
    b.run(1);
    assert_eq!(since(&b), [[0; 3]; 0], "both sound on");
    song(&mut b, SongCommand::Notes { remove: vec![note(0, 300, 62)], add: vec![note(0, 200, 62)] }).unwrap();
    b.run(1);
    assert_eq!(since(&b), [[0; 3]; 0], "it is the same note, only shorter");
    song(&mut b, SongCommand::Notes { remove: vec![note(0, 300, 60)], add: vec![] }).unwrap();
    b.run(1);
    assert_eq!(since(&b), [[0x80, 60, 0]]);
    song(&mut b, SongCommand::Undo).unwrap();
    b.run(1);
    assert_eq!(since(&b), [[0x80, 60, 0]], "not struck again in its middle, and 62 sounds on");
    b.run(7000);
    // The release of the note that came back is played as it stands there.
    let rest = [[0x80, 60, 0], [0x80, 62, 0], [0x90, 64, 100], [0x80, 64, 0], [0x80, 60, 0]];
    assert_eq!(since(&b), rest);
}

#[test]
fn a_change_that_takes_one_of_two_strikes_away_releases_one() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60), note(10, 200, 60)]);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(500);
    assert_eq!(messages(&b), [[0x90, 60, 100], [0x90, 60, 100]]);
    song(&mut b, SongCommand::Notes { remove: vec![note(10, 200, 60)], add: vec![] }).unwrap();
    b.run(1);
    assert_eq!(messages(&b)[2..], [[0x80, 60, 0]], "the second strike ends now");
    b.run(6000);
    assert_eq!(messages(&b)[2..], [[0x80, 60, 0], [0x80, 60, 0]], "and the first one where the song ends it");
    assert_eq!(hanging(&b), []);
}

/// A key that the song ended already, as for a channel that went to another
/// synthesizer, gets its release as on the Atari, but it is for nobody:
/// there it would end a key struck on the keyboard.
#[test]
fn a_release_of_a_key_the_song_ended_already_ends_nothing() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 12, 60)]);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(50);
    b.engine.command(Command::Synth { channel: 0, port: Some("another".into()) }, b.now).unwrap();
    keys(&mut b, &[0x90, 60, 99]);
    b.run(1000);
    let played: Vec<_> = b.played.iter().map(|(_, p)| (p.message.clone(), p.ends_nothing)).collect();
    let expected =
        [([0x90, 60, 100], false), ([0x80, 60, 0], false), ([0x90, 60, 99], false), ([0x80, 60, 0], true)];
    assert_eq!(played, expected.map(|(m, e)| (m.to_vec(), e)));
}

/// What was played for a channel and not sent yet was meant for the port it
/// had then. It is not sent to the port that has it now.
#[test]
fn what_a_channel_played_before_it_moved_does_not_follow_it() {
    let mut b = Bench::online();
    opened(&mut b, 1, &[(0, 0xC0, 5, 0), (0, 0x90, 60, 100), (0, 0xC1, 6, 0)], false);
    b.engine.command(Command::Synth { channel: 0, port: Some("first".into()) }, b.now).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.engine.command(Command::Synth { channel: 0, port: Some("second".into()) }, b.now).unwrap();
    b.run(1);
    assert_eq!(messages(&b), [vec![0xC1, 6]], "only the other channel's");
    song(&mut b, SongCommand::Stop).unwrap();
    b.run(1);
    assert_eq!(messages(&b), [vec![0xC1, 6]], "and nothing is left to release");
}

#[test]
fn a_channel_that_gets_another_synthesizer_ends_its_notes_first() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60), Note { channel: 1, ..note(0, 300, 61) }]);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(50);
    b.played.clear();
    let port = |port: &str| Command::Synth { channel: 0, port: Some(port.into()) };
    b.engine.command(port("another"), b.now).unwrap();
    b.engine.command(port("another"), b.now).unwrap();
    b.run(1);
    assert_eq!(messages(&b), [[0x80, 60, 0]]);
    song(&mut b, SongCommand::Stop).unwrap();
    b.run(1);
    assert_eq!(messages(&b), [[0x80, 60, 0], [0x81, 61, 0]], "and not once more on the new one");
}

#[test]
fn what_the_file_has_is_known_or_the_song_counts_as_unsaved() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 10, 60)]);
    let written = b.engine.state().session.revision;
    // Undone while the file was being written.
    song(&mut b, SongCommand::Undo).unwrap();
    song(&mut b, SongCommand::Saved { name: "First".into(), revision: written }).unwrap();
    assert!(b.engine.state().session.unsaved, "the file has a note, the song has none");
    assert_eq!(song(&mut b, SongCommand::New { confirmed: false }), Err(Refusal::SongUnsaved));
    let saved = |b: &mut Bench| {
        let revision = b.engine.state().session.revision;
        song(b, SongCommand::Saved { name: "First".into(), revision }).unwrap();
    };
    saved(&mut b);
    assert!(!b.engine.state().session.unsaved);

    // What is saved can be come back to.
    for bpm in [121, 122] {
        song(&mut b, SongCommand::Tempo { bpm }).unwrap();
    }
    saved(&mut b);
    song(&mut b, SongCommand::Tempo { bpm: 123 }).unwrap();
    song(&mut b, SongCommand::Undo).unwrap();
    let session = &b.engine.state().session;
    assert_eq!((session.song.bpm(), session.unsaved), (122, false));

    // A save that ends late leaves open what the file has.
    song(&mut b, SongCommand::Tempo { bpm: 124 }).unwrap();
    let written = b.engine.state().session.revision;
    song(&mut b, SongCommand::Bars { bars: 9 }).unwrap();
    song(&mut b, SongCommand::Saved { name: "First".into(), revision: written }).unwrap();
    for _ in 0..2 {
        song(&mut b, SongCommand::Undo).unwrap();
        assert!(b.engine.state().session.unsaved, "it is not the song with 122 any more");
    }
    assert_eq!(b.engine.state().session.song.bpm(), 122);
    saved(&mut b);

    // A controller that is captured as it stands there changes nothing.
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 1, 5]);
    saved(&mut b);
    let revision = b.engine.state().session.revision;
    keys(&mut b, &[0xB0, 1, 5]);
    let session = &b.engine.state().session;
    assert_eq!((session.revision, session.unsaved), (revision, false));
}

#[test]
fn a_faster_tempo_does_not_play_what_was_not_due() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Tempo { bpm: 30 }).unwrap();
    let notes: Vec<_> = (0..10).map(|tick| note(tick, 1, 60 + tick as u8)).collect();
    add(&mut b, &notes);
    song(&mut b, SongCommand::Play).unwrap();
    // A tick takes 83.3 ms, so most of the first one has passed.
    b.run(80);
    song(&mut b, SongCommand::Tempo { bpm: 250 }).unwrap();
    assert_eq!(b.engine.state().session.position, 0);
    // And 10 ms from now on.
    b.run(1);
    assert_eq!(b.engine.state().session.position, 1);
    b.run(20);
    assert_eq!(b.engine.state().session.position, 3);
}

#[test]
fn many_notes_are_changed_in_one_go_as_one_by_one() {
    let notes: Vec<_> = (0..600u32)
        .map(|i| Note {
            channel: (i % 3) as u8,
            velocity: 1 + (i % 100) as u8,
            ..note(i * 7 % 96, i % 5 * 6, 60 + (i % 4) as u8)
        })
        .collect();
    let (mut at_once, mut one_by_one) = (Bench::online(), Bench::online());
    add(&mut at_once, &notes);
    notes.iter().for_each(|note| add(&mut one_by_one, &[*note]));
    assert_eq!(events(&at_once), events(&one_by_one));
    let gone: Vec<_> = notes.iter().step_by(3).copied().collect();
    song(&mut at_once, SongCommand::Notes { remove: gone.clone(), add: notes[..50].to_vec() }).unwrap();
    for note in &gone {
        song(&mut one_by_one, SongCommand::Notes { remove: vec![*note], add: vec![] }).unwrap();
    }
    add(&mut one_by_one, &notes[..50]);
    assert_eq!(events(&at_once), events(&one_by_one));
    let missing = SongCommand::Notes { remove: vec![gone[0], gone[0], gone[0], gone[0]], add: vec![] };
    assert_eq!(song(&mut at_once, missing), Err(Refusal::NoSuchNote));
    assert_eq!(events(&at_once), events(&one_by_one), "nothing of it was done");

    // The engine is not kept from its MIDI for long.
    let mut b = Bench::online();
    song(&mut b, SongCommand::Bars { bars: 900 }).unwrap();
    let many: Vec<_> = (0..40_000).map(|i| note(i * 2, 1, 60)).collect();
    let start = std::time::Instant::now();
    add(&mut b, &many);
    assert_eq!(b.engine.state().session.song.events().len(), 80_000);
    song(&mut b, SongCommand::Notes { remove: many, add: vec![] }).unwrap();
    assert_eq!(b.engine.state().session.song.events().len(), 0);
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

/// Also when all of them begin or end at the same tick.
#[test]
fn many_notes_of_one_tick_are_changed_in_time() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Bars { bars: 900 }).unwrap();
    let start = std::time::Instant::now();
    let one_start: Vec<_> = (0..40_000).map(|_| note(192, 0, 60)).collect();
    add(&mut b, &one_start);
    assert_eq!(b.engine.state().session.song.events().len(), 80_000);
    song(&mut b, SongCommand::Notes { remove: one_start, add: vec![] }).unwrap();
    assert_eq!(b.engine.state().session.song.events().len(), 0);
    let one_end: Vec<_> = (0..40_000).map(|i| note(192 + i, 40_000 - i, 60)).collect();
    add(&mut b, &one_end);
    assert_eq!(b.engine.state().session.song.notes(0, 0, 90_000).len(), 40_000);
    assert!(start.elapsed() < Duration::from_secs(20), "{:?}", start.elapsed());
}

#[test]
fn a_bar_of_a_full_song_is_cleared_whole_or_not_at_all() {
    let mut b = Bench::online();
    let mut all: Vec<_> = (0..MAX_EVENTS - 1).map(|_| (0, 0xB0, 1, 64)).collect();
    all.push((96, 0x90, 60, 100));
    opened(&mut b, 4, &all, false);
    let before = b.engine.state().session.revision;
    // The note that reaches into the bar would need a release before it.
    assert_eq!(song(&mut b, SongCommand::ClearBar { bar: 2 }), Err(Refusal::SongFull));
    assert_eq!(b.engine.state().session.revision, before);
    song(&mut b, SongCommand::ClearBar { bar: 1 }).unwrap();
    assert_eq!(b.engine.state().session.song.events().len(), MAX_EVENTS - 1);
}

#[test]
fn a_clock_that_ended_does_not_go_on_with_a_late_pulse() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60)]);
    song(&mut b, SongCommand::Clock { source: Clock::Recorder }).unwrap();
    press(&mut b, Mmc::Play);
    b.engine.receive(&[0xFA, 0xF8], b.now);
    assert_eq!(b.engine.state().session.playback, Playback::Playing);
    // Nobody asked the engine for a while, and then a pulse comes first.
    b.now += Duration::from_millis(1500);
    b.engine.receive(&[0xF8], b.now);
    assert_eq!(b.engine.state().session.playback, Playback::Stopped);
    b.played.extend(b.engine.played().into_iter().map(|p| (b.now, p)));
    assert_eq!(hanging(&b), []);
}

#[test]
fn files_that_are_damaged_or_odd_are_told_apart() {
    let one: Song = serde_json::from_value(
        serde_json::json!({ "bars": 1, "bpm": 120, "events": [[0, 0x90, 60, 100], [10, 0x80, 60, 0]] }),
    )
    .unwrap();
    let file = one.to_midi();
    assert!(Song::from_midi(&file).unwrap().own);
    // No track at all is not an empty song.
    let mut none = file.clone();
    none[11] = 0;
    assert!(matches!(Song::from_midi(&none), Err(SongError::Damaged)));
    // Events behind the end of the track are left out, and that is said.
    let mut more = file.clone();
    more.extend([0, 0x90, 62, 10]);
    let length = (more.len() - 22) as u32;
    more[18..22].copy_from_slice(&length.to_be_bytes());
    let opened = Song::from_midi(&more).unwrap();
    assert_eq!((opened.song, opened.own), (one, false));
    assert!(opened.changes.iter().any(|change| change.contains("behind its end")), "{:?}", opened.changes);

    // A key struck again right after a very short stroke, in a file with finer steps.
    let mut fine = b"MThd\0\0\0\x06\0\0\0\x01\x01\xE0MTrk\0\0\0\x15".to_vec();
    fine.extend([
        0, 0x90, 60, 100, 1, 0x80, 60, 0, 1, 0x90, 60, 90, 0x83, 0x5E, 0x80, 60, 0, 0, 0xFF, 0x2F, 0,
    ]);
    let opened = Song::from_midi(&fine).unwrap();
    let stroke = |start, length, velocity| Note { start, length, channel: 0, key: 60, velocity };
    assert_eq!(opened.song.notes(0, 0, 96), [stroke(0, 1, 100), stroke(1, 23, 90)]);
}

#[test]
fn a_keyboard_on_a_port_of_its_own_is_not_heard_twice() {
    for apart in [false, true] {
        let mut b = Bench::online();
        b.engine.keyboard_apart(apart);
        song(&mut b, SongCommand::Capture { on: true }).unwrap();
        song(&mut b, SongCommand::Play).unwrap();
        b.run(100);
        // The same key arrives on the recorder's port too, through a cable from OUT to IN.
        keys(&mut b, &[0x90, 60, 90]);
        b.engine.receive(&[0x90, 60, 90], b.now);
        b.run(100);
        keys(&mut b, &[0x80, 60, 0]);
        b.engine.receive(&[0x80, 60, 0], b.now);
        // A fader moved on the recorder is still the song's.
        b.engine.receive(&[0xB0, 7, 99], b.now);
        song(&mut b, SongCommand::Stop).unwrap();
        let once = vec![(4, 0x90, 60, 90), (9, 0x80, 60, 0), (9, 0xB0, 7, 99)];
        let twice =
            vec![(4, 0x90, 60, 90), (4, 0x90, 60, 90), (9, 0x80, 60, 0), (9, 0x80, 60, 0), (9, 0xB0, 7, 99)];
        assert_eq!(events(&b), if apart { once } else { twice }, "{apart}");
    }
}

#[test]
fn a_song_does_not_wait_for_a_recorder_that_did_not_start() {
    let mut b = Bench::online();
    add(&mut b, &[note(0, 380, 60)]);
    song(&mut b, SongCommand::Clock { source: Clock::Recorder }).unwrap();
    b.engine.command(Command::Transport { action: Mmc::Play, confirmed: false }, b.now).unwrap();
    b.run(500);
    assert_eq!(b.engine.state().session.playback, Playback::Waiting);
    assert_eq!(song(&mut b, SongCommand::Clock { source: Clock::Internal }), Err(Refusal::SongPlays));
    b.run(1500);
    assert_eq!(b.engine.state().session.playback, Playback::Stopped);
    song(&mut b, SongCommand::Clock { source: Clock::Internal }).unwrap();
}

#[test]
fn notes_and_places_are_written_as_they_are_read() {
    for key in 0..=127 {
        assert_eq!(vs_engine::key_named(&vs_engine::key_name(key)), Some(key));
    }
    let keys = [("C4", 60), ("c#4", 61), ("Db4", 61), ("A0", 21), ("C-1", 0), ("G9", 127), ("Bb3", 58)];
    for (text, key) in keys {
        assert_eq!(vs_engine::key_named(text), Some(key), "{text}");
    }
    for text in ["", "H4", "C", "C10", "G#9", "Cb-1", "C4 ", "60", "C#b4"] {
        assert_eq!(vs_engine::key_named(text), None, "{text}");
    }
    for tick in [0, 1, 23, 24, 95, 96, 4000 * 96 + 37] {
        assert_eq!(vs_engine::tick_at(&vs_engine::place(tick)), Some(tick));
    }
    let places = [("1.1", 0), ("1.2", 24), ("3.4.23", 2 * 96 + 3 * 24 + 23), ("2", 96), ("2.1.00", 96)];
    for (text, tick) in places {
        assert_eq!(vs_engine::tick_at(text), Some(tick), "{text}");
    }
    for text in ["", "0.1", "1.0", "1.5", "1.1.24", "1.1.1.1", "x", "1.", "-1.1", "99999999999.1"] {
        assert_eq!(vs_engine::tick_at(text), None, "{text}");
    }
    let note = Note { start: 96 + 36, length: 6, channel: 1, key: 59, velocity: 100 };
    assert_eq!(note.to_string(), "B3 at 2.2.12, 6 ticks, velocity 100");
}

#[test]
fn what_a_song_may_do_to_the_mixer_is_part_of_what_is_saved() {
    let mut b = Bench::online();
    opened(&mut b, 2, &[(0, 0xB0, 7, 3)], true);
    let before = b.engine.state().session.clone();
    assert!(!before.unsaved);
    song(&mut b, SongCommand::Moves { on: false }).unwrap();
    let chosen = b.engine.state().session.clone();
    assert!(chosen.unsaved && chosen.revision > before.revision);
    assert_eq!(song(&mut b, SongCommand::New { confirmed: false }), Err(Refusal::SongUnsaved));
    // A save that began before the choice does not have it.
    song(&mut b, SongCommand::Saved { name: "Take".into(), revision: before.revision }).unwrap();
    assert!(b.engine.state().session.unsaved);
    song(&mut b, SongCommand::Saved { name: "Take".into(), revision: chosen.revision }).unwrap();
    assert!(!b.engine.state().session.unsaved);
    // Taken back it is a change again, and made again it is what the file has.
    song(&mut b, SongCommand::Moves { on: true }).unwrap();
    assert!(b.engine.state().session.unsaved);
    song(&mut b, SongCommand::Moves { on: false }).unwrap();
    let session = b.engine.state().session.clone();
    assert!(!session.unsaved);
    // Said once more it changes nothing.
    song(&mut b, SongCommand::Moves { on: false }).unwrap();
    assert_eq!(b.engine.state().session.revision, session.revision);
    // A song that is opened without it is as its file has it.
    opened(&mut b, 2, &[(0, 0xB0, 7, 3)], false);
    assert!(!b.engine.state().session.unsaved);
}

#[test]
fn a_late_save_over_the_file_of_the_open_song_shows() {
    let mut b = Bench::online();
    let open = |b: &mut Bench| {
        let open = SongCommand::Open {
            name: Some("Take".into()),
            song: Song::default(),
            moves: true,
            confirmed: true,
        };
        song(b, open).unwrap();
    };
    open(&mut b);
    add(&mut b, &[note(0, 10, 60)]);
    // Another desk begins to save this, and is slow.
    let written = b.engine.state().session.revision;
    open(&mut b);
    assert!(!b.engine.state().session.unsaved);
    song(&mut b, SongCommand::Saved { name: "Other".into(), revision: written }).unwrap();
    assert!(!b.engine.state().session.unsaved, "that was another file");
    song(&mut b, SongCommand::Saved { name: "Take".into(), revision: written }).unwrap();
    let session = &b.engine.state().session;
    assert_eq!((session.name.as_deref(), session.unsaved), (Some("Take"), true));
    assert_eq!(session.notice, "The file Take was written with an older song. Save again to keep this one.");
    assert_eq!(song(&mut b, SongCommand::New { confirmed: false }), Err(Refusal::SongUnsaved));
}

#[test]
fn a_bar_from_a_song_that_leaves_the_mixer_alone_is_pasted_without_what_would_move_it() {
    let (level, pan) = (Strip::Track(0).cc(Param::Level).unwrap(), Strip::Track(0).cc(Param::Pan).unwrap());
    let events = [
        (0, 0x90, 60, 100),
        (2, 0xB0 | level.0, level.1, 3),
        (4, 0xB0, 1, 9),
        (6, 0xB0 | pan.0, pan.1, 5),
        (12, 0x80, 60, 0),
    ];
    for (from, to, kept) in [(false, true, 3), (true, true, 5), (false, false, 5), (true, false, 5)] {
        let mut b = Bench::online();
        opened(&mut b, 2, &events, from);
        let clip = b.engine.state().session.song.copy_bar(0, from);
        opened(&mut b, 2, &[], to);
        song(&mut b, SongCommand::Paste { bar: 1, clip }).unwrap();
        let session = b.engine.state().session.clone();
        assert_eq!(session.song.events().len(), kept, "{from} {to}");
        let told = session.notice == "Pasted without the controllers that would move the recorder's mixer.";
        assert_eq!(told, kept == 3, "{from} {to}: {}", session.notice);
        // The note and the wheel are there in any case.
        assert_eq!(session.song.notes(0, TICKS_PER_BAR, 2 * TICKS_PER_BAR), [note(TICKS_PER_BAR, 12, 60)]);
        // Played, nothing of it reaches the mixer unasked.
        song(&mut b, SongCommand::Play).unwrap();
        b.run(3000);
        let moved = b.sent.iter().any(|(_, m)| m[0] & 0xF0 == 0xB0);
        assert_eq!(moved, from && to, "{from} {to}");
    }
}

#[test]
fn a_track_that_the_file_does_not_announce_is_read_and_told() {
    let notes = |key: u8| -> Vec<u8> { vec![0, 0x90, key, 100, 10, 0x80, key, 0] };
    let two = file(1, 24, &[&notes(60), &notes(64)]);
    assert_eq!(Song::from_midi(&two).unwrap().changes.len(), 0);
    let mut one = two.clone();
    one[11] = 1;
    let opened = Song::from_midi(&one).unwrap();
    assert_eq!(opened.song.events().len(), 4);
    assert_eq!(opened.changes, ["The file says it has 1 track and has 2. All were read."]);
    // What follows the tracks and is no track is left alone.
    let mut junk = two.clone();
    junk.extend(b"junk");
    assert_eq!(Song::from_midi(&junk).unwrap().changes.len(), 0);
    junk.extend([0, 0, 0, 9, 1]);
    assert_eq!(Song::from_midi(&junk).unwrap().changes.len(), 0);
}

/// Keys with a strike and no release after it, which would sound to the end.
fn open_strikes(song: &Song) -> Vec<(u8, u8)> {
    let mut down = std::collections::BTreeMap::new();
    for event in song.events() {
        match event.key() {
            Some((key, 0)) => *down.entry((event.channel(), key)).or_insert(0) -= 1,
            Some((key, _)) => *down.entry((event.channel(), key)).or_insert(0) += 1,
            None => {}
        }
    }
    down.into_iter().filter(|(_, n)| *n > 0).map(|(key, _)| key).collect()
}

#[test]
fn what_is_saved_or_undone_while_a_key_is_held_has_whole_notes() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(50);
    // The window and vsctl save the song as the state shows it.
    let file = b.engine.state().session.song.to_midi();
    let revision = b.engine.state().session.revision;
    song(&mut b, SongCommand::Saved { name: "Take".into(), revision }).unwrap();
    let reopened = Song::from_midi(&file).unwrap().song;
    assert_eq!(reopened.notes(0, 0, 384), [Note { start: 0, length: 2, channel: 0, key: 60, velocity: 90 }]);
    b.run(50);
    keys(&mut b, &[0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(0, 0x90, 60, 90), (4, 0x80, 60, 0)]);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(*b.engine.state().session.song, reopened, "back to what the file has");
    assert!(!b.engine.state().session.unsaved);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(events(&b), []);
}

#[test]
fn a_held_key_keeps_its_length_when_the_song_changes() {
    let changes: [SongCommand; 2] =
        [SongCommand::Tempo { bpm: 119 }, SongCommand::Notes { remove: vec![], add: vec![note(250, 4, 62)] }];
    for change in changes {
        let mut b = Bench::online();
        song(&mut b, SongCommand::Capture { on: true }).unwrap();
        song(&mut b, SongCommand::Play).unwrap();
        keys(&mut b, &[0x90, 60, 90]);
        b.run(50);
        song(&mut b, change.clone()).unwrap();
        assert_eq!(open_strikes(&b.engine.state().session.song), [], "{change:?}");
        b.run(450);
        let released = b.engine.state().session.position;
        keys(&mut b, &[0x80, 60, 0]);
        b.run(20);
        song(&mut b, SongCommand::Stop).unwrap();
        let held = b.engine.state().session.song.notes(0, 0, 96);
        assert_eq!(
            held,
            [Note { start: 0, length: released, channel: 0, key: 60, velocity: 90 }],
            "{change:?}"
        );
        assert!(released > 20, "{change:?}");
        // Every step back has whole notes.
        while song(&mut b, SongCommand::Undo).is_ok() {
            assert_eq!(open_strikes(&b.engine.state().session.song), [], "{change:?}");
        }
    }
}

/// Struck again in the tick of a short stroke, which moves it a tick on, and
/// stopped before that tick: it ends where it begins, not before.
#[test]
fn a_stroke_moved_a_tick_on_and_stopped_ends_where_it_begins() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 100, 0x80, 60, 0, 0x90, 60, 90]);
    song(&mut b, SongCommand::Stop).unwrap();
    let stroke = |start, length, velocity| Note { start, length, channel: 0, key: 60, velocity };
    assert_eq!(b.engine.state().session.song.notes(0, 0, 96), [stroke(0, 1, 100), stroke(1, 0, 90)]);
    assert_eq!(open_strikes(&b.engine.state().session.song), []);
}

/// Two short strokes in the last tick but one: the last release has no room
/// behind its strike and stays in the song.
#[test]
fn short_strokes_in_the_last_tick_but_one_keep_their_releases() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Locate { tick: 382 }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 100, 0x80, 60, 0, 0x90, 60, 90, 0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    let all = [(382, 0x90, 60, 100), (383, 0x80, 60, 0), (383, 0x90, 60, 90), (383, 0x80, 60, 0)];
    assert_eq!(events(&b), all);
}

/// Two strikes of one key before a release, as from two keyboards on one
/// channel: each gets one of the two releases.
#[test]
fn two_strikes_of_one_key_get_two_releases() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    for (bytes, wait) in
        [([0x90, 60, 90], 30), ([0x90, 60, 80], 30), ([0x80, 60, 0], 40), ([0x80, 60, 0], 10)]
    {
        keys(&mut b, &bytes);
        b.run(wait);
    }
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(0, 0x90, 60, 90), (1, 0x90, 60, 80), (2, 0x80, 60, 0), (4, 0x80, 60, 0)]);
}

/// The release ends the stroke that was struck first. A second stroke in the
/// tick of that release is not the one it ends.
#[test]
fn of_two_strikes_the_first_one_is_ended_first() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(100);
    let again = b.engine.state().session.position;
    keys(&mut b, &[0x90, 60, 80, 0x80, 60, 0]);
    b.run(100);
    let released = b.engine.state().session.position;
    keys(&mut b, &[0x80, 60, 0]);
    b.run(20);
    song(&mut b, SongCommand::Stop).unwrap();
    assert!(0 < again && again < released);
    // The first note ends where the second one begins.
    assert_eq!(
        events(&b),
        [(0, 0x90, 60, 90), (again, 0x80, 60, 0), (again, 0x90, 60, 80), (released, 0x80, 60, 0)]
    );
    let stroke = |start, length, velocity| Note { start, length, channel: 0, key: 60, velocity };
    let notes = b.engine.state().session.song.notes(0, 0, 96);
    assert_eq!(notes, [stroke(0, again, 90), stroke(again, released - again, 80)]);
}

/// A note that is taken out of the song while its key is still down is gone:
/// its release does not come back, and nothing more is there to undo.
#[test]
fn a_note_taken_out_while_its_key_is_held_stays_out() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(50);
    let held = b.engine.state().session.song.notes(0, 0, 96);
    assert_eq!(held.len(), 1);
    song(&mut b, SongCommand::Notes { remove: held, add: vec![] }).unwrap();
    let revision = b.engine.state().session.revision;
    assert_eq!(events(&b), []);
    b.run(200);
    keys(&mut b, &[0x80, 60, 0]);
    b.run(20);
    assert_eq!((events(&b), b.engine.state().session.revision), (vec![], revision));
    // One step back is the note, whole.
    song(&mut b, SongCommand::Undo).unwrap();
    let song = &b.engine.state().session.song;
    assert_eq!((song.notes(0, 0, 96).len(), open_strikes(song)), (1, vec![]));
}

/// A strike goes into the song with its release, or not at all.
#[test]
fn a_strike_without_room_for_its_release_is_not_captured() {
    let mut b = Bench::online();
    let events: Vec<_> = (0..MAX_EVENTS - 1).map(|_| (0, 0xB0, 1, 64)).collect();
    opened(&mut b, 4, &events, false);
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 100]);
    let session = &b.engine.state().session;
    assert_eq!((session.song.events().len(), session.capture), (MAX_EVENTS - 1, false));
    assert_eq!(open_strikes(&session.song), []);
    assert!(session.notice.contains("full"), "{}", session.notice);
}

#[test]
fn a_short_note_repeated_in_a_file_ends_after_it_begins() {
    // At 480 ticks a beat all four events are moved to our first tick. The
    // second strike goes behind the end of the first, and its release
    // behind it.
    let quick: &[u8] = &[0, 0x90, 60, 100, 1, 0x80, 60, 0, 1, 0x90, 60, 90, 1, 0x80, 60, 0];
    let opened = Song::from_midi(&file(0, 480, &[quick])).unwrap().song;
    let stroke = |start, velocity| Note { start, length: 1, channel: 0, key: 60, velocity };
    assert_eq!(opened.notes(0, 0, 96), [stroke(0, 100), stroke(1, 90)]);
    assert_eq!(open_strikes(&opened), []);
}

#[test]
fn a_song_that_plays_by_itself_goes_on_when_the_recorder_is_told_to_play() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Clock { source: Clock::Recorder }).unwrap();
    add(&mut b, &[note(0, 300, 60)]);
    song(&mut b, SongCommand::Play).unwrap();
    b.run(40);
    press(&mut b, Mmc::Play);
    b.run(1500);
    let session = &b.engine.state().session;
    // 1540 ms at 20.8 ms a tick.
    assert_eq!((session.playback, session.position), (Playback::Playing, 73), "{}", session.notice);
    // Once the recorder's clock comes, the song follows it, and ends with it.
    b.engine.receive(&[0xFA, 0xF8], b.now);
    assert_eq!(b.engine.state().session.position, 1);
    b.run(1100);
    assert_eq!(b.engine.state().session.playback, Playback::Stopped);
    assert_eq!(hanging(&b), []);
}

#[test]
fn a_place_is_not_chosen_while_the_recorder_records() {
    let stop = mmc(DEVICE, Mmc::Stop);
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60)]);
    b.arm(1);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.speed = PLAYS;
    b.run(100);
    b.sent.clear();
    let refused = song(&mut b, SongCommand::Locate { tick: 96 });
    assert_eq!(refused, Err(Refusal::Recording));
    assert_eq!(Refusal::Recording.to_string(), "The recorder is recording. Wait until it has stopped.");
    b.run(5);
    assert!(!b.sent.iter().any(|(_, m)| *m == stop), "the take goes on");
    assert!(b.engine.state().record.is_on());
    assert_eq!(b.engine.state().session.playback, Playback::Playing);
    // Without a recording, both stop there, as before.
    let mut b = Bench::online();
    add(&mut b, &[note(0, 300, 60)]);
    press(&mut b, Mmc::Play);
    b.run(100);
    song(&mut b, SongCommand::Locate { tick: 96 }).unwrap();
    b.run(5);
    assert!(b.sent.iter().any(|(_, m)| *m == stop));
    let session = &b.engine.state().session;
    assert_eq!((session.playback, session.position), (Playback::Stopped, 96));
}

#[test]
fn the_last_of_two_values_at_one_time_is_the_one_captured_over() {
    let mut b = Bench::online();
    opened(&mut b, 1, &[(0, 0xB0, 7, 82), (0, 0xB0, 7, 10)], true);
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    b.engine.receive(&[0xB0, 7, 82], b.now);
    assert_eq!(events(&b), [(0, 0xB0, 7, 82), (0, 0xB0, 7, 82)]);
    assert!(b.engine.state().session.unsaved);
    // The value that counts there now is captured as it stands: nothing changes.
    let revision = b.engine.state().session.revision;
    b.engine.receive(&[0xB0, 7, 82], b.now);
    assert_eq!(b.engine.state().session.revision, revision);
}

#[test]
fn undoing_a_slower_tempo_does_not_play_what_was_not_due() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Tempo { bpm: 250 }).unwrap();
    let notes: Vec<_> = (0..10).map(|tick| note(tick, 1, 60 + tick as u8)).collect();
    add(&mut b, &notes);
    song(&mut b, SongCommand::Tempo { bpm: 30 }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    // A tick takes 83.3 ms, so most of the first one has passed.
    b.run(80);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(b.engine.state().session.song.bpm(), 250);
    assert_eq!(b.engine.state().session.position, 0);
    // And 10 ms from now on, as after setting that tempo.
    b.run(1);
    assert_eq!(b.engine.state().session.position, 1);
    b.run(20);
    assert_eq!(b.engine.state().session.position, 3);
}

#[test]
fn a_song_does_not_wait_for_the_clock_of_a_recorder_that_went_silent() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Clock { source: Clock::Recorder }).unwrap();
    press(&mut b, Mmc::Play);
    assert_eq!(b.engine.state().session.playback, Playback::Waiting);
    b.answering = false;
    b.run(20_000);
    let state = b.engine.state();
    assert_eq!((state.link, state.session.playback), (vs_engine::Link::Silent, Playback::Stopped));
}

/// Two strikes of one key held into a bar that is cleared: each ends before
/// it, so none sounds to the end of the song.
#[test]
fn a_cleared_bar_ends_every_strike_held_into_it() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Locate { tick: 94 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(22);
    keys(&mut b, &[0x90, 60, 80]);
    b.run(22);
    assert_eq!(b.engine.state().session.position, 96);
    song(&mut b, SongCommand::ClearBar { bar: 1 }).unwrap();
    keys(&mut b, &[0x80, 60, 0, 0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(94, 0x90, 60, 90), (95, 0x90, 60, 80), (95, 0x80, 60, 0), (95, 0x80, 60, 0)]);
    assert_eq!(open_strikes(&b.engine.state().session.song), []);
}

/// Capture goes on over the end of a loop. A key held there ends there, as
/// on the Atari, and all passes are one take, undone as one.
#[test]
fn the_passes_of_a_loop_are_one_take() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Locate { tick: 382 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Loop { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    b.run(50);
    let again = b.engine.state().session.position;
    assert!(again < 382);
    keys(&mut b, &[0x80, 60, 0, 0x90, 62, 80]);
    b.run(25);
    keys(&mut b, &[0x80, 62, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    let take = events(&b);
    assert_eq!(take[..2].iter().map(|e| (e.1, e.2)).collect::<Vec<_>>(), [(0x90, 62), (0x80, 62)]);
    assert_eq!(take[2..], [(382, 0x90, 60, 90), (383, 0x80, 60, 0)]);
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(events(&b), []);
    assert!(!b.engine.state().session.can_undo);
    song(&mut b, SongCommand::Redo).unwrap();
    assert_eq!(events(&b), take);
}

/// The same key struck early in the pass and held over the end of the loop
/// ends at the end: its release in the next pass ends nothing, and does not
/// cut the note short.
#[test]
fn a_key_held_over_the_end_of_a_loop_ends_there() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Locate { tick: 300 }).unwrap();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Loop { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0x90, 60, 90]);
    let last = b.engine.state().session.song.end() - 1;
    while b.engine.state().session.position >= 300 {
        b.run(10);
    }
    b.run(100);
    let again = b.engine.state().session.position;
    assert!((1..300).contains(&again), "{again}");
    keys(&mut b, &[0x80, 60, 0]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(300, 0x90, 60, 90), (last, 0x80, 60, 0)]);
}

/// With no step before it, such a take leaves nothing to undo.
#[test]
fn a_first_take_that_ends_where_it_began_leaves_nothing_to_undo() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 1, 10]);
    song(&mut b, SongCommand::Stop).unwrap();
    let file = b.engine.state().session.song.to_midi();
    open(&mut b, &file);
    assert!(!b.engine.state().session.can_undo);
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 1, 20]);
    assert!(b.engine.state().session.can_undo, "while the take differs");
    keys(&mut b, &[0xB0, 1, 10]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(0, 0xB0, 1, 10)]);
    let session = &b.engine.state().session;
    assert!(!session.can_undo && !session.unsaved);
}

/// A take that leaves the song as it was is nothing to undo or to save.
#[test]
fn a_take_that_ends_where_it_began_is_no_step() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 1, 10]);
    song(&mut b, SongCommand::Stop).unwrap();
    let revision = b.engine.state().session.revision;
    song(&mut b, SongCommand::Saved { name: "Take".into(), revision }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 1, 20, 0xB0, 1, 10]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(0, 0xB0, 1, 10)]);
    assert!(!b.engine.state().session.unsaved);
    // One step back is before the first take.
    song(&mut b, SongCommand::Undo).unwrap();
    assert_eq!(events(&b), []);
}

/// A bank is for the program change after it. Two banks with a program
/// change between them are both kept, in their order.
#[test]
fn a_bank_is_captured_with_the_program_it_chooses() {
    let mut b = Bench::online();
    song(&mut b, SongCommand::Capture { on: true }).unwrap();
    song(&mut b, SongCommand::Play).unwrap();
    keys(&mut b, &[0xB0, 0, 1, 0xC0, 10, 0xB0, 0, 2, 0xC0, 11]);
    song(&mut b, SongCommand::Stop).unwrap();
    assert_eq!(events(&b), [(0, 0xB0, 0, 1), (0, 0xC0, 10, 0), (0, 0xB0, 0, 2), (0, 0xC0, 11, 0)]);
}

/// Many keyboards send a release with a velocity, or a strike without one.
/// Such a release ends the same stroke as a plain one, and stays as it came.
#[test]
fn a_release_ends_the_same_stroke_whatever_it_looks_like() {
    let stroke = |start, length, velocity| Note { start, length, channel: 0, key: 60, velocity };
    for off in [[0x80, 60, 0], [0x80, 60, 64], [0x90, 60, 0]] {
        let mut b = Bench::online();
        song(&mut b, SongCommand::Capture { on: true }).unwrap();
        song(&mut b, SongCommand::Play).unwrap();
        keys(&mut b, &[0x90, 60, 90]);
        b.run(100);
        keys(&mut b, &off);
        song(&mut b, SongCommand::Stop).unwrap();
        assert_eq!(events(&b), [(0, 0x90, 60, 90), (4, off[0], 60, off[2])], "{off:02x?}");

        // Struck again, and the first stroke let go in the same tick.
        let mut b = Bench::online();
        song(&mut b, SongCommand::Capture { on: true }).unwrap();
        song(&mut b, SongCommand::Play).unwrap();
        keys(&mut b, &[0x90, 60, 90]);
        b.run(100);
        keys(&mut b, &[0x90, 60, 80]);
        keys(&mut b, &off);
        b.run(100);
        keys(&mut b, &[0x80, 60, 0]);
        song(&mut b, SongCommand::Stop).unwrap();
        let notes = b.engine.state().session.song.notes(0, 0, 96);
        assert_eq!(notes, [stroke(0, 4, 90), stroke(4, 5, 80)], "{off:02x?}");
        assert_eq!(open_strikes(&b.engine.state().session.song), [], "{off:02x?}");
    }
}

/// How long a tick takes in a full song, with a captured key held or not,
/// and with or without a copy of the state kept from tick to tick, as the
/// link keeps one for the window. Run it with `--ignored --nocapture`.
#[test]
#[ignore]
fn a_tick_of_a_full_song_with_a_held_key_is_timed() {
    let end = u64::from(999 * TICKS_PER_BAR);
    let all = MAX_EVENTS as u64 - 10;
    let events: Vec<_> = (0..all).map(|i| ((i * end / all) as u32, 0xB1, 1, (i % 128) as u8)).collect();
    for (held, kept) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut b = Bench::new();
        opened(&mut b, 999, &events, false);
        song(&mut b, SongCommand::Capture { on: true }).unwrap();
        song(&mut b, SongCommand::Play).unwrap();
        if held {
            keys(&mut b, &[0x90, 60, 90]);
        }
        let mut copy = std::sync::Arc::new(b.engine.state().clone());
        let from = b.engine.state().session.position;
        let started = std::time::Instant::now();
        for _ in 0..2000 {
            b.run(1);
            if kept {
                copy = std::sync::Arc::new(b.engine.state().clone());
            }
        }
        let ticks = b.engine.state().session.position - from;
        let each = started.elapsed() / ticks;
        println!(
            "held {held}, state kept {kept}: {ticks} ticks, {each:?} each, revision {}",
            copy.session.revision
        );
    }
}
