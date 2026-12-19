//! The mixer with faders that moves the recorder's, an Akai MIDImix. The
//! numbers are those that the real one sent.
mod common;
use common::Bench;
use std::time::Duration;
use vs_engine::{COLUMN, Command, Link, Refusal, SongCommand, Surface, Value, dark};
use vs_proto::*;

const FX1: Param = Param::Send(Bus::Fx(Unit::Fx1), SendPart::Level);
const FX2: Param = Param::Send(Bus::Fx(Unit::Fx2), SendPart::Level);
/// The first controller of each column: two knobs, the pan and the fader.
const COLUMNS: [u8; 8] = [16, 20, 24, 28, 46, 50, 54, 58];
const FADER_1: u8 = 19;
const MUTES: [u8; 8] = [1, 4, 7, 10, 13, 16, 19, 22];
const ARMS: [u8; 8] = [3, 6, 9, 12, 15, 18, 21, 24];
const LEFT: u8 = 25;
const RIGHT: u8 = 26;
const SOLO: u8 = 27;

const fn track(number: u8) -> Strip {
    Strip::Track(number - 1)
}

/// A recorder with all levels at 100, pans in the middle and sends at 0.
fn bench() -> Bench {
    let mut b = Bench::online();
    b.engine.surface_open(true);
    b
}

fn turn(b: &mut Bench, number: u8, way: &[u8]) {
    for value in way {
        b.engine.surface_moved(&[0xB0, number, *value], b.now);
        b.run(10);
    }
    // The recorder may be asked first what it has.
    b.run(100);
}

fn press(b: &mut Bench, button: u8) {
    b.engine.surface_moved(&[0x90, button, 127], b.now);
    b.run(60);
    b.engine.surface_moved(&[0x80, button, 127], b.now);
    b.run(400);
}

/// Everything sent but questions: controllers, data and the transport.
fn changes(b: &Bench) -> Vec<&[u8]> {
    let asks = |m: &[u8]| m[0] == 0xF0 && (m[5] == 0x11 || m[5..10] == [0x12, 5, 0, 0, 4]);
    b.sent.iter().map(|(_, m)| &m[..]).filter(|m| !asks(m)).collect()
}

fn value(b: &Bench, strip: Strip, param: Param) -> Option<u8> {
    b.engine.state().strip(strip)[param].get()
}

fn register(b: &Bench, strip: Strip, param: Param) -> u8 {
    b.registers[&strip.address(param).unwrap().bytes()]
}

fn put(b: &mut Bench, strip: Strip, param: Param, value: u8) {
    b.registers.insert(strip.address(param).unwrap().bytes(), value);
}

/// Reads the mixer again, after the recorder's registers were changed.
fn read(b: &mut Bench) {
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    b.run(2000);
}

/// Waits until this setting of track 1 was not read for a while.
fn until_old(b: &mut Bench, param: Param) {
    b.run(20_000);
    let at = track(1).address(param).unwrap();
    let covers = |m: &[u8]| {
        let count = u32::from(m[10]) * 128 + u32::from(m[11]);
        at.distance(Addr::new(m[6], m[7], m[8])).is_some_and(|d| d < count)
    };
    let lately = |b: &Bench| {
        let questions =
            b.sent.iter().rev().take_while(|(sent, _)| b.now - *sent < Duration::from_millis(350));
        questions.map(|(_, m)| m).any(|m| m.len() == 14 && covers(m))
    };
    while lately(b) {
        b.run(10);
    }
}

#[test]
fn every_control_moves_its_own_setting() {
    let mut b = bench();
    assert_eq!(COLUMN, [FX1, FX2, Param::Pan, Param::Level]);
    for (button, first) in [(RIGHT, 9), (LEFT, 1)] {
        press(&mut b, button);
        for (column, start) in (0..).zip(COLUMNS) {
            for (number, param) in (start..).zip(COLUMN) {
                let (strip, before) = (track(first + column), value(&b, track(first + column), param));
                let all: Vec<_> = b.registers.clone().into_iter().collect();
                // Two steps over the value, and on to one that no other setting has.
                let there = before.unwrap();
                let new = 30 + column + first;
                turn(&mut b, number, &[there, new]);
                b.run(500);
                assert_eq!(register(&b, strip, param), new, "{strip} {param:?}");
                assert_eq!(b.engine.state().strip(strip)[param], Value::Reported(new));
                let changed = all.iter().filter(|(at, v)| b.registers[at] != *v).count();
                assert_eq!(changed, 1, "and nothing else");
            }
        }
    }
}

#[test]
fn a_control_moves_nothing_before_it_passes_the_recorders_value() {
    let mut b = bench();
    let there = |b: &Bench| value(b, track(1), Param::Level);
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), None, "it has not said where it is");
    turn(&mut b, FADER_1, &[0, 3, 40, 97, 99]);
    assert_eq!(there(&b), Some(100));
    assert!(changes(&b).is_empty());
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), Some(99));
    // A quick move has steps of 3, so it need not stop on the value itself.
    turn(&mut b, FADER_1, &[102]);
    assert_eq!((there(&b), b.engine.state().waiting(track(1), Param::Level)), (Some(102), None));
    // It is held now, also with a jump and a long time later.
    b.run(5000);
    turn(&mut b, FADER_1, &[20, 127, 0]);
    b.run(400);
    assert_eq!(register(&b, track(1), Param::Level), 0);

    // The others were not touched, and one that comes from above waits too.
    assert_eq!(value(&b, track(2), Param::Level), Some(100));
    turn(&mut b, FADER_1 + 4, &[127, 110, 101]);
    assert_eq!(value(&b, track(2), Param::Level), Some(100));
    turn(&mut b, FADER_1 + 4, &[100, 98]);
    assert_eq!(value(&b, track(2), Param::Level), Some(98));
}

/// Where a fader was before its first message is not known, so that message
/// passes nothing.
#[test]
fn the_first_word_of_a_control_is_not_a_way() {
    let mut b = bench();
    turn(&mut b, FADER_1, &[101]);
    assert_eq!(value(&b, track(1), Param::Level), Some(100));
    // At the same place there is nothing to pass.
    turn(&mut b, FADER_1 + 4, &[100, 95]);
    assert_eq!(value(&b, track(2), Param::Level), Some(95));
    // After the cable was out, it can be anywhere.
    b.engine.surface_open(false);
    b.engine.surface_open(true);
    assert_eq!(b.engine.state().surface.at, Surface::default().at);
    turn(&mut b, FADER_1 + 4, &[20]);
    assert_eq!(value(&b, track(2), Param::Level), Some(95));
}

#[test]
fn another_bank_lets_go_of_every_control() {
    let mut b = bench();
    put(&mut b, track(9), Param::Level, 50);
    read(&mut b);
    turn(&mut b, FADER_1, &[100, 80]);
    press(&mut b, RIGHT);
    assert_eq!(b.engine.state().surface.bank, 1);
    // It stands at 80. Track 9 is at 50.
    turn(&mut b, FADER_1, &[70, 60]);
    assert_eq!(value(&b, track(9), Param::Level), Some(50));
    assert_eq!(b.engine.state().waiting(track(9), Param::Level), Some(60));
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), None, "that track is not its own now");
    turn(&mut b, FADER_1, &[49, 30]);
    assert_eq!(value(&b, track(9), Param::Level), Some(30));
    // And back: track 1 is where it was left, and the fader is not.
    press(&mut b, LEFT);
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), Some(30));
    turn(&mut b, FADER_1, &[40]);
    assert_eq!(value(&b, track(1), Param::Level), Some(80));
    // The button of the bank that is in use changes nothing.
    turn(&mut b, FADER_1, &[80, 60]);
    press(&mut b, LEFT);
    turn(&mut b, FADER_1, &[10]);
    assert_eq!(value(&b, track(1), Param::Level), Some(10));
}

#[test]
fn a_level_that_changes_elsewhere_has_to_be_passed_again() {
    let mut b = bench();
    let set = |value| Command::Set { strip: track(1), param: Param::Level, value };
    turn(&mut b, FADER_1, &[100, 80]);
    b.run(1000);
    b.engine.command(set(30), b.now).unwrap();
    b.run(1000);
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), Some(80));
    turn(&mut b, FADER_1, &[82]);
    assert_eq!(value(&b, track(1), Param::Level), Some(30), "moved in the window");
    turn(&mut b, FADER_1, &[29]);
    b.run(1000);
    // Now on the recorder.
    let (channel, cc) = track(1).cc(Param::Level).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, 90], b.now);
    put(&mut b, track(1), Param::Level, 90);
    turn(&mut b, FADER_1, &[35]);
    assert_eq!(value(&b, track(1), Param::Level), Some(90));
}

/// The recorder can send a fader's value back some moments later.
#[test]
fn an_echo_of_an_older_value_does_not_shake_a_moving_fader_off() {
    let mut b = bench();
    let (channel, cc) = track(1).cc(Param::Level).unwrap();
    turn(&mut b, FADER_1, &[100, 90, 80]);
    b.engine.receive(&[0xB0 | channel, cc, 90], b.now);
    assert_eq!(value(&b, track(1), Param::Level), Some(90));
    turn(&mut b, FADER_1, &[78]);
    assert_eq!(value(&b, track(1), Param::Level), Some(78));
}

#[test]
fn another_song_or_a_new_connection_lets_go_at_once() {
    let mut b = bench();
    turn(&mut b, FADER_1, &[100, 80]);
    b.registers.insert([1, 0, 0], b'X');
    put(&mut b, track(1), Param::Level, 30);
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    let came = |b: &mut Bench, level| {
        while b.engine.state().strip(track(1))[Param::Level] != Value::Reported(level) {
            b.run(1);
        }
    };
    came(&mut b, 30);
    assert!(b.engine.state().song.as_deref().is_some_and(|song| song.starts_with('X')));
    turn(&mut b, FADER_1, &[79]);
    assert_eq!(value(&b, track(1), Param::Level), Some(30));
    // The same when the cable was out for a moment.
    turn(&mut b, FADER_1, &[30, 35]);
    b.engine.lost("unplugged");
    put(&mut b, track(1), Param::Level, 90);
    b.engine.connected(b.now);
    came(&mut b, 90);
    turn(&mut b, FADER_1, &[40]);
    assert_eq!(value(&b, track(1), Param::Level), Some(90));
}

#[test]
fn nothing_is_sent_for_values_that_are_not_known() {
    let mut b = Bench::new();
    b.engine.surface_open(true);
    turn(&mut b, FADER_1, &[100, 80]);
    press(&mut b, MUTES[0]);
    press(&mut b, ARMS[0]);
    assert!(b.sent.is_empty());
    assert_eq!(b.engine.state().surface.at[0][3], Some(80));
    let notice = b.engine.state().notice.clone();
    assert_eq!(notice, Bench::new().engine.state().notice, "why there is no recorder stays on view");
    press(&mut b, RIGHT);
    assert_eq!(b.engine.state().surface.bank, 1, "the bank is the mixer's own");
    // What it said before the recorder was there counts as its place, and the
    // port stays open through it.
    press(&mut b, LEFT);
    b.start();
    assert!(b.engine.state().surface.open);
    turn(&mut b, FADER_1, &[81]);
    assert_eq!(value(&b, track(1), Param::Level), Some(100));
    turn(&mut b, FADER_1, &[101]);
    assert_eq!(value(&b, track(1), Param::Level), Some(101));
    // The recorder stops answering.
    b.answering = false;
    b.run(10_000);
    assert_eq!(b.engine.state().link, Link::Silent);
    let notice = b.engine.state().notice.clone();
    b.sent.clear();
    turn(&mut b, FADER_1, &[60]);
    assert!(changes(&b).is_empty());
    assert_eq!(b.engine.state().notice, notice);
}

#[test]
fn mute_and_arm_do_what_the_windows_buttons_do() {
    let mut b = bench();
    let status = |b: &Bench, number| b.engine.state().strip(track(number)).track_status().unwrap();
    for (bank, first) in [(RIGHT, 9), (LEFT, 1)] {
        press(&mut b, bank);
        for (column, (mute, arm)) in (0..).zip(MUTES.into_iter().zip(ARMS)) {
            let number = first + column;
            b.sent.clear();
            press(&mut b, mute);
            assert_eq!(status(&b, number), TrackStatus::Mute, "track {number}");
            press(&mut b, mute);
            assert_eq!(status(&b, number), TrackStatus::Play);
            press(&mut b, arm);
            assert_eq!((status(&b, number), b.engine.state().armed()), (TrackStatus::Arm, 1 << (number - 1)));
            press(&mut b, arm);
            assert_eq!((status(&b, number), b.engine.state().armed()), (TrackStatus::Play, 0));
            let sent = changes(&b);
            assert_eq!(sent.len(), 4, "one message each: {sent:02X?}");
            assert!(sent.iter().all(|m| m[0] & 0xF0 == 0xB0), "and no word to the transport");
        }
    }
    // A track can be muted in two places. One press clears both.
    put(&mut b, track(3), Param::Mute, 1);
    put(&mut b, track(3), Param::Status, TrackStatus::Mute.to_register());
    read(&mut b);
    press(&mut b, MUTES[2]);
    assert_eq!((value(&b, track(3), Param::Mute), status(&b, 3)), (Some(0), TrackStatus::Play));
    assert_eq!(register(&b, track(3), Param::Mute), 0);
    put(&mut b, track(4), Param::Mute, 1);
    read(&mut b);
    press(&mut b, MUTES[3]);
    assert_eq!((value(&b, track(4), Param::Mute), status(&b, 4)), (Some(0), TrackStatus::Play));
}

#[test]
fn sends_of_a_linked_pair_go_to_the_strip_that_has_them() {
    let mut b = bench();
    put(&mut b, track(3), Param::Link, 1);
    put(&mut b, track(4), Param::Link, 1);
    read(&mut b);
    turn(&mut b, COLUMNS[3], &[0, 33]);
    b.run(500);
    assert_eq!((register(&b, track(3), FX1), register(&b, track(4), FX1)), (33, 0));
    assert_eq!(b.engine.state().waiting(track(4), FX1), None, "it has no send of its own");
    // Level and pan are each strip's own. A pan of 0 does not exist.
    turn(&mut b, COLUMNS[3] + 2, &[64, 0]);
    b.run(500);
    assert_eq!((register(&b, track(3), Param::Pan), register(&b, track(4), Param::Pan)), (64, 1));
    assert_eq!(b.engine.state().waiting(track(4), Param::Pan), None, "it is as low as it goes");
}

#[test]
fn master_solo_and_send_all_change_nothing() {
    let mut b = bench();
    press(&mut b, SOLO);
    // With SOLO held the mute buttons have numbers of their own.
    (2..=23).step_by(3).for_each(|button| press(&mut b, button));
    turn(&mut b, 62, &[0, 100, 127]);
    for number in (16..=31).chain(46..=62) {
        b.engine.surface_moved(&[0xB0, number, 70], b.now);
    }
    // Another channel is not the mixer's, and neither are other messages.
    b.engine.surface_moved(&[0xB1, FADER_1, 100, 0xB1, FADER_1, 20, 0x91, 1, 127, 0xC0, 1], b.now);
    b.run(500);
    assert!(changes(&b).is_empty());
    assert_eq!(b.engine.state().surface.at, [[Some(70); 4]; 8], "but now it is known where all are");
    assert_eq!(b.engine.state().waiting(track(8), Param::Pan), Some(70));
}

/// Lamps that are lit, by the button they are in.
fn follow(lamps: &mut Vec<u8>, b: &mut Bench) -> usize {
    let told = b.engine.lamps();
    for [status, button, velocity] in &told {
        assert_eq!(*status, 0x90);
        lamps.retain(|lamp| lamp != button);
        if *velocity > 0 {
            lamps.push(*button);
        }
    }
    lamps.sort_unstable();
    told.len()
}

#[test]
fn the_lamps_show_what_the_recorder_has() {
    let mut b = Bench::online();
    assert!(b.engine.lamps().is_empty(), "there is no mixer");
    put(&mut b, track(2), Param::Mute, 1);
    put(&mut b, track(5), Param::Status, TrackStatus::Mute.to_register());
    put(&mut b, track(8), Param::Status, TrackStatus::Arm.to_register());
    put(&mut b, track(16), Param::Status, TrackStatus::Arm.to_register());
    read(&mut b);
    b.engine.surface_open(true);
    // It may have been left with any lamp lit, so it hears about each.
    let mut lit: Vec<u8> = (1..=27).collect();
    assert_eq!(follow(&mut lit, &mut b), 18);
    lit.retain(|lamp| !(2..=23).step_by(3).any(|solo| solo == *lamp) && *lamp != SOLO);
    assert_eq!(lit, [MUTES[1], MUTES[4], ARMS[7], LEFT]);
    assert_eq!(follow(&mut lit, &mut b), 0, "once");

    press(&mut b, ARMS[0]);
    assert_eq!(follow(&mut lit, &mut b), 1);
    assert_eq!(lit, [ARMS[0], MUTES[1], MUTES[4], ARMS[7], LEFT]);
    press(&mut b, RIGHT);
    follow(&mut lit, &mut b);
    assert_eq!(lit, [ARMS[7], RIGHT]);

    // One that the recorder does not mute does not stay lit.
    b.engine.surface_moved(&[0x90, MUTES[0], 127], b.now);
    follow(&mut lit, &mut b);
    assert_eq!(lit, [MUTES[0], ARMS[7], RIGHT]);
    // The model takes every controller, so its register is put back by hand.
    b.run(5);
    put(&mut b, track(9), Param::Status, TrackStatus::Play.to_register());
    b.run(1000);
    follow(&mut lit, &mut b);
    assert_eq!(lit, [ARMS[7], RIGHT]);

    // Without a recorder only the bank is known.
    b.engine.lost("unplugged");
    follow(&mut lit, &mut b);
    assert_eq!(lit, [RIGHT]);
    for [status, button, velocity] in dark() {
        assert_eq!((status, velocity), (0x90, 0));
        lit.retain(|lamp| *lamp != button);
    }
    assert!(lit.is_empty());
    b.engine.surface_open(false);
    assert!(b.engine.lamps().is_empty());
}

#[test]
fn its_moves_are_captured_into_the_playing_song() {
    let mut b = bench();
    for command in [SongCommand::Moves { on: true }, SongCommand::Capture { on: true }, SongCommand::Play] {
        b.engine.command(Command::Song(command), b.now).unwrap();
    }
    b.run(300);
    turn(&mut b, FADER_1, &[60, 100, 80]);
    b.run(300);
    let (channel, cc) = track(1).cc(Param::Level).unwrap();
    let song = b.engine.state().session.song.clone();
    let moves: Vec<_> = song.events().iter().filter(|e| e.status & 0xF0 == 0xB0).collect();
    assert!(!moves.is_empty() && moves.iter().all(|e| (e.status & 15, e.a) == (channel, cc)));
    assert_eq!(moves.last().unwrap().b, 80);
}

#[test]
fn its_port_is_chosen_without_a_recorder() {
    let mut b = Bench::new();
    let port = Some("MIDI Mix MIDI 1".to_owned());
    b.engine.command(Command::Surface { port: port.clone() }, b.now).unwrap();
    assert_eq!(b.engine.state().ports.surface, port);
    b.engine.command(Command::Surface { port: None }, b.now).unwrap();
    assert_eq!(b.engine.state().ports.surface, None);
}

/// A mix is on purpose, also for a fader that is being moved.
#[test]
fn a_fader_that_is_moved_while_a_mix_is_recalled_keeps_out_of_it() {
    let mut b = bench();
    for at in [100, 110, 120] {
        b.engine.surface_moved(&[0xB0, FADER_1, at], b.now);
        b.run(60);
    }
    assert_eq!(value(&b, track(1), Param::Level), Some(120));
    b.run(500);
    b.engine.surface_moved(&[0xB0, FADER_1, 119], b.now);
    let mix = Mix { levels: [30; 16], pans: [64; 16] };
    b.engine.command(Command::RecallMix { mix, confirmed: true }, b.now).unwrap();
    for at in [118, 117, 116, 121] {
        b.run(60);
        b.engine.surface_moved(&[0xB0, FADER_1, at], b.now);
    }
    b.run(3000);
    assert_eq!(register(&b, track(1), Param::Level), 30);
    assert_eq!(b.engine.state().notice, "The recorder confirmed the mix.");
    assert_eq!(b.engine.state().waiting(track(1), Param::Level), Some(121));
    // It can be fetched from there.
    turn(&mut b, FADER_1, &[28]);
    assert_eq!(register(&b, track(1), Param::Level), 28);

    // In the moment before the mix is written it could still pass the old level.
    let (channel, cc) = track(2).cc(Param::Level).unwrap();
    put(&mut b, track(2), Param::Level, 100);
    b.engine.surface_moved(&[0xB0, FADER_1 + 4, 110], b.now);
    b.engine.receive(&[0xB0 | channel, cc, 100], b.now);
    b.engine.command(Command::RecallMix { mix, confirmed: true }, b.now).unwrap();
    b.engine.surface_moved(&[0xB0, FADER_1 + 4, 90], b.now);
    b.run(3000);
    assert_eq!(register(&b, track(2), Param::Level), 30);

    // And the hold does not outlast a mix that is set quickly.
    turn(&mut b, FADER_1 + 4, &[25, 35]);
    b.engine.surface_moved(&[0xB0, FADER_1 + 4, 36], b.now);
    assert_eq!(value(&b, track(2), Param::Level), Some(36));
    let last = b.now;
    b.engine.command(Command::RecallMix { mix, confirmed: true }, b.now).unwrap();
    while b.engine.state().notice != "The recorder confirmed the mix." {
        b.run(1);
    }
    assert!(b.now - last < Duration::from_millis(450), "{:?}", b.now - last);
    turn(&mut b, FADER_1 + 4, &[37]);
    assert_eq!(register(&b, track(2), Param::Level), 30);
}

/// Also less than half a second after the control moved it.
#[test]
fn a_level_set_elsewhere_is_not_taken_back_by_the_hand_on_the_fader() {
    let mut b = bench();
    let set = |strip, value| Command::Set { strip, param: Param::Level, value };
    turn(&mut b, FADER_1, &[100, 120]);
    let (channel, cc) = track(1).cc(Param::Level).unwrap();
    b.engine.command(set(track(2), 50), b.now).unwrap();
    b.engine.receive(&[0xB0 | channel, cc, 100], b.now);
    b.engine.surface_moved(&[0xB0, FADER_1, 118], b.now);
    assert_eq!(value(&b, track(1), Param::Level), Some(118), "another track's is nothing to it");
    b.engine.command(set(track(1), 60), b.now).unwrap();
    turn(&mut b, FADER_1, &[117, 116]);
    b.run(500);
    assert_eq!(register(&b, track(1), Param::Level), 60);
}

/// The recorder's own faders are moved, and it says nothing of it.
#[test]
fn a_value_that_was_read_long_ago_is_read_again_before_it_is_passed() {
    for (number, param) in (COLUMNS[0]..).zip(COLUMN) {
        let mut b = bench();
        let has = |b: &Bench| (register(b, track(1), param), value(b, track(1), param).unwrap());
        put(&mut b, track(1), param, 100);
        read(&mut b);
        turn(&mut b, number, &[98]);
        until_old(&mut b, param);
        put(&mut b, track(1), param, 30);
        // All in one go, so that the last word comes before the answer.
        b.engine.surface_moved(&[0xB0, number, 99, number, 101, number, 103], b.now);
        assert_eq!(has(&b), (30, 100), "not known yet");
        b.run(500);
        assert_eq!(has(&b), (30, 30), "{param:?}");
        // And when it did pass it, it has it as soon as the answer is there.
        until_old(&mut b, param);
        put(&mut b, track(1), param, 40);
        b.engine.surface_moved(&[0xB0, number, 45, number, 20], b.now);
        assert_eq!(has(&b), (40, 30), "{param:?}");
        b.run(500);
        assert_eq!(has(&b), (20, 20), "{param:?}");
    }
}

/// While the recorder records it is asked nothing, so the last value counts.
#[test]
fn faders_go_on_while_it_records_and_the_buttons_of_the_tracks_do_not() {
    let mut b = bench();
    b.arm(1);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.speed = 2.756;
    b.run(4000);
    assert!(b.engine.state().record.is_on());
    b.sent.clear();
    press(&mut b, ARMS[1]);
    assert_eq!(b.engine.state().notice, "The recorder is recording. Wait until it has stopped.");
    press(&mut b, MUTES[0]);
    assert!(changes(&b).is_empty());
    assert_eq!(b.engine.state().armed(), 1);
    for at in [100, 80] {
        b.engine.surface_moved(&[0xB0, FADER_1, at], b.now);
    }
    assert_eq!(value(&b, track(1), Param::Level), Some(80));
}

#[test]
fn another_mixer_is_not_open_until_its_port_is() {
    let mut b = bench();
    let choose = |port: &str| Command::Surface { port: Some(port.into()) };
    b.engine.command(choose("MIDI Mix"), b.now).unwrap();
    assert!(!b.engine.state().surface.open);
    b.engine.surface_open(true);
    b.engine.command(choose("MIDI Mix"), b.now).unwrap();
    assert!(b.engine.state().surface.open, "the same one");
    // The recorder's port is no mixer, as long as a recorder answers there.
    b.engine.ports().recorder = Some("UM-ONE".into());
    assert_eq!(b.engine.command(choose("UM-ONE"), b.now), Err(Refusal::RecordersPort));
    assert_eq!(b.engine.state().ports.surface.as_deref(), Some("MIDI Mix"));
    b.engine.lost("unplugged");
    b.engine.command(choose("UM-ONE"), b.now).unwrap();
}
