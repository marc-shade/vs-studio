mod common;
use common::{Bench, DEVICE};
use std::time::Duration;
use vs_engine::{Command, Link, Motion, Record, Refusal, State, Value};
use vs_proto::{Addr, Algorithm, EQ_MODE, Mmc, Param, Routes, Row, Strip, TrackStatus, Unit, UnitParam, dt1};

const T3: Strip = Strip::Track(2);

fn level(value: u8) -> Command {
    Command::Set { strip: T3, param: Param::Level, value }
}

fn transport(action: Mmc) -> Command {
    Command::Transport { action, confirmed: false }
}

/// Connected, with track 1 armed and the record command just sent.
fn recording() -> Bench {
    let mut b = Bench::online();
    b.arm(1);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.sent.clear();
    b
}

fn transport_state(state: &State) -> (Motion, bool, Record) {
    (state.motion, state.motion_reported, state.record)
}

#[test]
fn connecting_only_reads_and_fills_every_strip() {
    let mut b = Bench::new();
    b.engine.connected(b.now);
    b.run(2000);
    for m in b.messages() {
        let read = m[0] == 0xF0 && (m[1] == 0x7E || m[5] == 0x11);
        assert!(read, "not a read: {m:02X?}");
    }
    let state = b.engine.state();
    assert_eq!((state.link, state.song.as_deref()), (Link::Online, Some("Tobias01")));
    assert_eq!(state.meters_on, Value::Reported(0));
    for strip in Strip::all() {
        for param in Param::ALL.into_iter().filter(|p| strip.address(*p).is_some()) {
            assert!(matches!(state.strip(strip)[param], Value::Reported(_)), "{strip} {param:?}");
        }
    }
}

#[test]
fn a_fast_drag_is_thinned_and_ends_on_the_last_value() {
    let mut b = Bench::online();
    for value in 0..100 {
        b.engine.command(level(value), b.now).unwrap();
        if value % 2 == 1 {
            b.run(1);
        }
    }
    b.run(100);
    let drags: Vec<_> = b.sent.iter().filter(|(_, m)| m[0] == 0xB2).collect();
    assert_eq!(drags.last().unwrap().1, [0xB2, 7, 99]);
    assert!((5..=12).contains(&drags.len()), "{} messages", drags.len());
    assert!(drags.windows(2).all(|w| w[1].0 - w[0].0 >= Duration::from_millis(5)));
}

#[test]
fn a_change_is_read_back_once_after_it_settles() {
    let mut b = Bench::online();
    b.engine.command(level(90), b.now).unwrap();
    b.run(200);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Sent(90));
    b.run(1800);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(90));
    assert_eq!(b.messages().len(), 2, "one change and one read: {:02X?}", b.messages());
}

#[test]
fn an_older_reply_does_not_pull_the_fader_back() {
    let mut b = Bench::online();
    b.delay = Duration::from_millis(200);
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    for _ in 0..40 {
        b.run(50);
        b.engine.command(level(17), b.now).unwrap();
        assert_eq!(b.engine.state().strip(T3)[Param::Level].get(), Some(17));
    }
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(17));
}

#[test]
fn a_refused_change_shows_what_the_recorder_kept() {
    let mut b = Bench::online();
    b.engine.command(Command::Track { track: 2, status: TrackStatus::Arm }, b.now).unwrap();
    b.run(100);
    b.registers.insert([2, 0, 2], 1);
    b.run(1000);
    let state = b.engine.state();
    assert_eq!(state.strip(T3).track_status(), Some(TrackStatus::Play));
    assert!(state.notice.contains("t3"), "{}", state.notice);
}

#[test]
fn a_silent_recorder_gets_three_attempts_and_an_explanation() {
    let mut b = Bench::new();
    b.answering = false;
    b.engine.connected(b.now);
    b.run(4600);
    assert_eq!(b.sent.len(), 3);
    let state = b.engine.state();
    assert_eq!(state.link, Link::Silent);
    for word in ["SysEx Rx and Tx", "Device ID", "cables"] {
        assert!(state.notice.contains(word), "{}", state.notice);
    }
    b.answering = true;
    b.run(7000);
    assert_eq!(b.engine.state().link, Link::Online, "found again without help");
}

#[test]
fn a_recorder_switched_off_turns_silent_and_comes_back() {
    let mut b = Bench::online();
    b.answering = false;
    b.run(7000);
    assert_eq!(b.engine.state().link, Link::Silent);
    assert_eq!(b.engine.command(level(1), b.now), Err(Refusal::NotConnected));
    b.registers.insert([2, 6, 0x22], 55);
    b.answering = true;
    b.run(8000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(55));
}

#[test]
fn losing_the_port_forgets_values_and_unsent_messages() {
    let mut b = Bench::online();
    b.engine.command(level(3), b.now).unwrap();
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    b.engine.lost("The MIDI cable was unplugged.");
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Unknown);
    b.run(100);
    assert!(b.sent.is_empty(), "sent after the loss: {:02X?}", b.sent);
    b.engine.connected(b.now);
    b.run(2000);
    assert!(b.messages().iter().all(|m| m[1] == 0x7E || m[5] == 0x11), "only reads on return");
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(100));
}

#[test]
fn unsafe_or_impossible_commands_send_nothing() {
    let mut b = Bench::online();
    let set = |strip, param, value| Command::Set { strip, param, value };
    for (command, why) in [
        (transport(Mmc::Record), Refusal::NeedsConfirmation),
        (Command::Transport { action: Mmc::Record, confirmed: true }, Refusal::NeedsConfirmation),
        (Command::Record { tracks: 0 }, Refusal::NothingArmed),
        (Command::Record { tracks: 1 }, Refusal::TracksUnchecked),
        (transport(Mmc::Store(0)), Refusal::NeedsConfirmation),
        (transport(Mmc::Recall(8)), Refusal::OutOfRange),
        (set(Strip::Input(0), Param::Status, 2), Refusal::OutOfRange),
        (set(T3, Param::Status, 2), Refusal::OutOfRange),
        (set(T3, Param::Pan, 0), Refusal::OutOfRange),
        (set(T3, Param::FaderGroup, 9), Refusal::OutOfRange),
        (Command::Track { track: 16, status: TrackStatus::Arm }, Refusal::OutOfRange),
    ] {
        assert_eq!(b.engine.command(command.clone(), b.now), Err(why), "{command:?}");
    }
    b.run(500);
    assert_eq!(b.messages(), [&[0u8; 0]; 0]);
}

#[test]
fn values_are_never_changed_before_they_were_read() {
    let mut b = Bench::new();
    b.registers.remove(&[2, 6, 0x22]);
    b.engine.connected(b.now);
    b.run(100);
    assert_eq!(b.engine.command(level(1), b.now), Err(Refusal::ValueUnknown));
}

#[test]
fn parameter_writes_keep_thirty_milliseconds_apart() {
    let mut b = Bench::online();
    for strip in Strip::all() {
        b.engine.command(Command::Set { strip, param: Param::Solo, value: 1 }, b.now).unwrap();
    }
    b.run(1000);
    assert_eq!(b.sent.iter().filter(|(_, m)| m[0] == 0xF0 && m[5..7] == [0x12, 2]).count(), 26);
    // Position requests are data messages as well.
    let writes: Vec<_> = b.sent.iter().filter(|(_, m)| m[0] == 0xF0 && m[5] == 0x12).collect();
    assert!(writes.len() > 26);
    assert!(writes.windows(2).all(|w| w[1].0 - w[0].0 >= Duration::from_millis(30)));
    b.run(3000);
    assert!(Strip::all().all(|s| b.engine.state().strip(s)[Param::Solo] == Value::Reported(1)));
}

#[test]
fn a_write_keeps_its_distance_from_a_position_request() {
    let mut b = Bench::online();
    while b.sent.last().is_none_or(|(at, m)| *at != b.now || m[5..7] != [0x12, 5]) {
        b.run(1);
    }
    let asked = b.now;
    b.engine.command(Command::Set { strip: T3, param: Param::Solo, value: 1 }, b.now).unwrap();
    b.run(50);
    let (at, _) = b.sent.iter().find(|(_, m)| m[5..7] == [0x12, 2]).unwrap();
    assert!(*at - asked >= Duration::from_millis(30), "{:?}", *at - asked);
}

#[test]
fn motion_follows_the_position_when_the_recorder_sends_no_clock() {
    let mut b = Bench::online();
    assert_eq!(b.engine.state().motion, Motion::Stopped);
    b.speed = 3.0; // 48 kHz is three blocks a millisecond.
    b.run(1000);
    assert_eq!(b.engine.state().motion, Motion::Playing, "started from the recorder's panel");
    let before = b.engine.state().position.unwrap().seconds();
    b.run(1000);
    let moved = b.engine.state().position.unwrap().seconds() - before;
    assert!((0.7..1.3).contains(&moved), "{moved}");
    b.speed = 30.0;
    b.run(1000);
    assert_eq!(b.engine.state().motion, Motion::Shuttling);
    b.speed = 0.0;
    b.run(1000);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
}

fn position_asks(b: &Bench) -> usize {
    b.sent.iter().filter(|(_, m)| m.len() == 12 && m[5..10] == [0x12, 5, 0, 0, 4]).count()
}

/// Seen on the real VS-1680 on 2026-12-19: while it plays it answers every
/// position request with "busy" and gives the position again once it stands.
#[test]
fn a_recorder_that_is_busy_while_it_plays_is_shown_playing_and_its_position_is_counted() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(1);
    b.position = 1000.0;
    b.run(500);
    assert_eq!(b.engine.state().position.map(|p| p.blocks), Some(1000));
    assert!(!b.engine.state().position_counted);
    let start = b.engine.state().position.unwrap().seconds();
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    b.speed = 2.756;
    b.run(400);
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Off));
    b.sent.clear();
    // The time runs on between the answers, which come four times a second.
    let mut shown = Vec::new();
    for _ in 0..300 {
        b.run(10);
        shown.push(b.engine.state().position.unwrap().blocks);
    }
    shown.dedup();
    assert!((28..=42).contains(&shown.len()), "{}", shown.len());
    let state = b.engine.state();
    assert_eq!(state.link, Link::Online);
    assert_eq!(transport_state(state), (Motion::Playing, true, Record::Off));
    assert!(state.position_counted);
    // Counted from when it was told to play, and at most a tenth of a second old.
    let counted = state.position.unwrap().seconds() - start;
    assert!((3.29..=3.41).contains(&counted), "{counted}");
    // No request waits for a position that does not come, and the recorder
    // is asked less often than while it winds.
    assert!((8..=13).contains(&position_asks(&b)), "{}", position_asks(&b));
    let reads = b.sent.iter().filter(|(_, m)| m.len() == 14 && m[5] == 0x11).count();
    assert!(reads >= 10, "{reads}");

    b.engine.command(transport(Mmc::Stop), b.now).unwrap();
    b.speed = 0.0;
    let stands = b.position as u32;
    b.run(1200);
    let state = b.engine.state();
    assert_eq!(transport_state(state), (Motion::Stopped, true, Record::Off));
    assert_eq!(state.position.map(|p| p.blocks), Some(stands));
    assert!(!state.position_counted);
}

/// Only the recorder knows where its locators are, so nothing is counted on.
#[test]
fn a_locator_recalled_while_it_plays_leaves_the_position_unknown_until_it_stands() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(1);
    b.position = 10_000.0;
    b.run(500);
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    b.speed = 2.756;
    b.run(2000);
    assert!(b.engine.state().position_counted);
    b.engine.command(transport(Mmc::Recall(0)), b.now).unwrap();
    b.position = 1000.0;
    b.run(5000);
    let state = b.engine.state();
    assert_eq!((state.motion, state.position, state.position_counted), (Motion::Playing, None, false));
    b.engine.command(transport(Mmc::Stop), b.now).unwrap();
    b.speed = 0.0;
    b.run(1200);
    assert_eq!(b.engine.state().position.map(|p| p.blocks), Some(b.position as u32));
}

/// Timecode takes over from a position that was counted.
#[test]
fn a_counted_position_ends_with_the_first_timecode() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(1);
    b.run(500);
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    b.speed = 2.756;
    b.run(1000);
    assert!(b.engine.state().position_counted);
    for piece in 0..16_u8 {
        b.engine.receive(&[0xF1, (piece % 8) << 4], b.now);
        b.run(10);
    }
    let state = b.engine.state();
    assert!(state.timecode.is_some());
    assert_eq!((state.position, state.position_counted), (None, false));
}

#[test]
fn play_and_stop_pressed_on_a_recorder_that_is_busy_while_it_plays_are_seen() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(1);
    b.run(500);
    b.speed = 2.756;
    b.run(600);
    let state = b.engine.state();
    assert_eq!(transport_state(state), (Motion::Playing, true, Record::Off));
    assert!(state.position_counted);
    b.run(2000);
    let counted = b.engine.state().position.unwrap().seconds();
    assert!((2.2..=2.61).contains(&counted), "{counted}");
    b.speed = 0.0;
    b.run(800);
    let state = b.engine.state();
    assert_eq!(transport_state(state), (Motion::Stopped, true, Record::Off));
    assert_eq!(state.position.map(|p| p.blocks), Some(b.position as u32));
    assert!(!state.position_counted);
}

#[test]
fn a_busy_answer_from_before_a_stop_took_effect_is_not_taken_for_playing() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(1);
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    b.speed = 2.756;
    b.run(1000);
    b.engine.command(transport(Mmc::Stop), b.now).unwrap();
    // The recorder plays on for a moment. The count ends with the command.
    b.run(1);
    let told = b.engine.state().position;
    b.run(600);
    assert_eq!(transport_state(b.engine.state()), (Motion::Stopped, false, Record::Off));
    assert_eq!(b.engine.state().position, told);
    // It did not stop at all.
    b.run(1000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Off));
}

#[test]
fn another_refusal_of_a_position_request_is_not_taken_for_playing() {
    let mut b = Bench::online();
    b.refuses_while_playing = Some(5);
    b.run(500);
    b.speed = 2.756;
    b.sent.clear();
    b.run(3000);
    let state = b.engine.state();
    assert_eq!(state.link, Link::Online);
    assert_eq!(transport_state(state), (Motion::Stopped, true, Record::Off));
    assert!(!state.position_counted);
    assert!(position_asks(&b) >= 8, "{}", position_asks(&b));
}

#[test]
fn recording_needs_the_tracks_that_were_agreed_to() {
    let mut b = Bench::online();
    b.arm(0b101);
    assert_eq!(b.engine.state().armed(), 0b101);
    for wrong in [0b001, 0b111] {
        assert_eq!(b.engine.command(Command::Record { tracks: wrong }, b.now), Err(Refusal::TracksUnchecked));
    }
    // Armed on the recorder's panel, and not noticed here yet.
    b.registers.insert([2, 0, 7], 2);
    b.run(3000);
    let late = b.engine.command(Command::Record { tracks: 0b101 }, b.now);
    assert_eq!(late, Err(Refusal::TracksUnchecked), "the check is too old");
    b.arm(0);
    assert_eq!(b.engine.state().armed(), 0b1000_0101);
    // A change on its way makes the check worthless until it is confirmed.
    b.engine.command(Command::Track { track: 7, status: TrackStatus::Play }, b.now).unwrap();
    for tracks in [0b101, 0b1000_0101] {
        assert_eq!(b.engine.command(Command::Record { tracks }, b.now), Err(Refusal::TracksUnchecked));
    }
    b.run(1000);
    b.sent.clear();
    b.engine.command(Command::Record { tracks: 0b101 }, b.now).unwrap();
    b.run(5);
    assert_eq!(b.sent[0].1, [0xF0, 0x7F, DEVICE, 6, 6, 0xF7]);
}

#[test]
fn recording_is_only_called_sent_until_it_ends() {
    follow_recording(false);
    follow_recording(true);
}

fn follow_recording(looks_late: bool) {
    let mut b = recording();
    b.looks_late = looks_late;
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, false, Record::Sent));
    b.run(1300); // It takes a while to start.
    b.speed = 3.0;
    b.run(2000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Sent));
    // One late reply must not look like the end of the recording.
    b.delay = Duration::from_millis(300);
    b.run(350);
    b.delay = Duration::from_millis(10);
    for _ in 0..1000 {
        b.run(1);
        assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Sent));
    }
    b.engine.command(transport(Mmc::PunchOut), b.now).unwrap();
    b.run(2000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::OutSent));
    b.speed = 0.0;
    b.run(2000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Stopped, true, Record::Off));
}

#[test]
fn a_recorder_that_does_not_start_recording_is_noticed() {
    let mut b = recording();
    b.run(2500);
    assert_eq!(b.engine.state().record, Record::Sent, "it may still start");
    b.run(2000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Stopped, true, Record::Off));
    assert!(b.engine.state().notice.contains("did not start"), "{}", b.engine.state().notice);
}

#[test]
fn buttons_pressed_on_the_recorder_are_followed() {
    let mut b = Bench::online();
    let press = |b: &mut Bench, button| b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, button, 0xF7], b.now);
    press(&mut b, 6);
    assert_eq!(transport_state(b.engine.state()), (Motion::Stopped, true, Record::Pressed));
    b.run(6000);
    assert_eq!(b.engine.state().record, Record::Pressed, "REC waits for PLAY as long as it takes");
    press(&mut b, 3);
    b.speed = 3.0;
    b.run(1000);
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Pressed));
    press(&mut b, 7);
    assert_eq!(b.engine.state().record, Record::Off);
    press(&mut b, 6);
    press(&mut b, 1);
    assert_eq!(transport_state(b.engine.state()), (Motion::Stopped, true, Record::Off));
    // Ours come back with our own device ID when the recorder passes MIDI on.
    b.engine.receive(&[0xF0, 0x7F, DEVICE, 6, 6, 0xF7], b.now);
    assert_eq!(b.engine.state().record, Record::Off);
}

#[test]
fn timecode_replaces_position_requests_and_its_end_means_stopped() {
    let mut b = Bench::online();
    for i in 0..400u32 {
        let piece = (i % 8) as u8;
        b.engine.receive(&[0xF1, piece << 4 | [5, 0, 2, 0, 1, 0, 0, 6][piece as usize]], b.now);
        b.run(8);
    }
    let late = b.sent.iter().filter(|(at, _)| *at > b.now - Duration::from_secs(2));
    let asked = late.filter(|(_, m)| m[5..7] == [0x12, 5]).count();
    assert_eq!(asked, 0, "position requests beside timecode");
    assert_eq!(b.engine.state().motion, Motion::Playing);
    assert_eq!(b.engine.state().timecode.unwrap().to_string(), "00:01:02:05");
    b.run(1000);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
}

#[test]
fn broken_meter_data_is_not_drawn() {
    let mut b = Bench::online();
    b.engine.command(Command::Meters { on: true }, b.now).unwrap();
    b.run(1000);
    assert_eq!(b.engine.state().meters_on, Value::Reported(1));
    // A lost byte shifts the pairs: 55 and up are not levels, 26 and up not strips.
    b.engine.receive(&[0xAF, 0, 20, 3, 100, 26, 5, 100, 4], b.now);
    let meters: Vec<_> = b.engine.state().strips.iter().map(|s| s.meter).collect();
    assert_eq!((meters[0], meters[3]), (Some(20), None));
    assert_eq!(meters.iter().flatten().count(), 1);
    b.engine.command(Command::Meters { on: false }, b.now).unwrap();
    b.engine.receive(&[0xAF, 0, 20], b.now);
    assert_eq!(b.engine.state().strips[0].meter, None);
}

#[test]
fn another_kind_of_device_is_not_driven() {
    let mut b = Bench::new();
    b.answering = false;
    b.engine.connected(b.now);
    b.run(5);
    b.engine.receive(&[0xF0, 0x7E, 0x10, 6, 2, 0x41, 0x14, 1, 0, 0, 0, 0, 0, 1, 0xF7], b.now);
    b.run(1000);
    assert_eq!(b.engine.state().link, Link::Silent);
    assert!(b.engine.state().notice.contains("VS-1680"));
    assert_eq!(b.sent.len(), 1);
}

#[test]
fn a_damaged_reply_is_asked_for_again() {
    let mut b = Bench::online();
    b.registers.insert([0, 6, 0x55], 1);
    b.answering = false;
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    b.run(300);
    let question = vs_proto::rq1(DEVICE, Addr::new(0, 6, 0x55), 1);
    // The position request that was open goes unanswered first.
    while !b.sent.iter().any(|(_, m)| *m == question) {
        b.run(1);
    }
    let mut bad = dt1(DEVICE, Addr::new(0, 6, 0x55), &[1]);
    bad[9] ^= 1;
    b.engine.receive(&bad, b.now);
    assert_eq!(b.engine.state().meters_on, Value::Reported(0));
    b.answering = true;
    b.run(1600);
    assert_eq!(b.sent.iter().filter(|(_, m)| *m == question).count(), 2);
    assert_eq!(b.engine.state().meters_on, Value::Reported(1));
}

#[test]
fn one_unanswered_question_does_not_end_the_connection() {
    let mut b = Bench::new();
    let rate = b.registers.remove(&[1, 0, 0x0C]).unwrap();
    b.engine.connected(b.now);
    b.run(12_000);
    let state = b.engine.state();
    assert_eq!((state.link, state.motion, state.position), (Link::Online, Motion::Stopped, None));
    assert!(matches!(state.strip(Strip::Input(9))[Param::FaderGroup], Value::Reported(0)));
    b.registers.insert([1, 0, 0x0C], rate);
    b.run(8000);
    let state = b.engine.state();
    assert!(state.position.is_some() && state.song.is_some(), "asked for again later");
}

#[test]
fn a_change_on_the_recorders_panel_is_noticed() {
    let mut b = Bench::online();
    b.registers.insert([2, 0, 5], 0x41);
    b.registers.insert([2, 6, 0x22], 12);
    b.run(8000);
    assert_eq!(b.engine.state().strips[5].track_status(), Some(TrackStatus::Mute));
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(12));
}

#[test]
fn recording_is_not_disturbed_by_mixer_reads() {
    let mut b = recording();
    b.run(1300);
    b.speed = 3.0;
    b.run(5000);
    assert!(b.sent.iter().all(|(_, m)| m[5] != 0x11), "{:02X?}", b.sent);
}

#[test]
fn another_song_replaces_everything() {
    let mut b = Bench::online();
    b.position = 48_000.0;
    b.run(500);
    let seconds = |b: &Bench| b.engine.state().position.unwrap().seconds();
    assert!((seconds(&b) - 16.0).abs() < 0.01);
    let epoch = b.engine.state().epoch;
    for (i, c) in b"Tape 2      \x01".iter().enumerate() {
        b.registers.insert([1, 0, i as u8], *c);
    }
    b.registers.insert([2, 6, 0x22], 12);
    b.run(3000);
    let state = b.engine.state();
    assert_eq!(state.song.as_deref(), Some("Tape 2"));
    assert_eq!(state.strip(T3)[Param::Level], Value::Reported(12));
    assert_eq!(state.epoch, epoch + 1);
    assert!((seconds(&b) - 48_000.0 * 16.0 / 44_100.0).abs() < 0.01, "{}", seconds(&b));
}

#[test]
fn nothing_from_before_a_silence_is_shown_after_it() {
    let mut b = Bench::online();
    b.answering = false;
    b.run(7000);
    let state = b.engine.state();
    assert_eq!((state.link, state.song.clone(), state.position), (Link::Silent, None, None));
    assert_eq!(state.strip(T3)[Param::Level], Value::Unknown);
    b.registers.insert([2, 6, 0x22], 55);
    b.answering = true;
    b.delay = Duration::from_millis(50);
    while b.engine.state().link != Link::Online {
        b.run(1);
    }
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Unknown);
    assert_eq!(b.engine.command(level(1), b.now), Err(Refusal::ValueUnknown));
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(55));
}

#[test]
fn a_new_device_id_is_followed() {
    let mut b = Bench::online();
    b.device = 3;
    b.registers.insert([2, 6, 0x22], 55);
    b.run(6000);
    let state = b.engine.state();
    assert_eq!((state.link, state.device), (Link::Online, 3));
    assert_eq!(state.strip(T3)[Param::Level], Value::Reported(55));
}

#[test]
fn a_recorder_that_only_says_who_it_is_is_not_online() {
    let mut b = Bench::online();
    b.registers.clear();
    b.run(8000);
    for _ in 0..20_000 {
        b.run(1);
        assert_ne!(b.engine.state().link, Link::Online);
    }
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Unknown);
    assert!(b.engine.state().notice.contains("does not answer questions"));
}

#[test]
fn slow_answers_do_not_stop_the_mixer_from_being_read() {
    let mut b = Bench::online();
    b.speed = 3.0;
    b.delay = Duration::from_millis(105);
    b.registers.insert([2, 6, 0x22], 12);
    b.run(8000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(12));
    assert_eq!(b.engine.state().motion, Motion::Playing);
    b.speed = 0.0;
    b.run(1000);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
}

#[test]
fn commands_are_numbered_and_a_refused_one_is_not() {
    let mut b = Bench::online();
    let first = b.engine.command(level(100), b.now).unwrap();
    assert_eq!(b.engine.state().commands, first);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Sent(100), "not confirmed by the old report");
    assert!(b.engine.command(transport(Mmc::Record), b.now).is_err());
    assert_eq!(b.engine.state().commands, first);
    b.registers.insert([2, 6, 0x25], 1);
    let read = b.engine.command(Command::ReadMixer, b.now).unwrap();
    assert!(read > first && b.engine.state().reading);
    while b.engine.state().reading {
        b.run(1);
    }
    assert_eq!(b.engine.state().strips[5][Param::Level], Value::Reported(1));
}

#[test]
fn a_stop_counts_only_when_the_recorder_shows_it() {
    let mut b = Bench::online();
    b.speed = 3.0;
    b.run(1000);
    b.engine.command(transport(Mmc::Stop), b.now).unwrap();
    assert!(!b.engine.state().motion_reported);
    b.run(2000); // The recorder did not get it.
    assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::Off));
}

#[test]
fn an_unanswered_read_leaves_the_fader_usable_while_recording() {
    let mut b = recording();
    b.run(1000);
    b.speed = 3.0;
    b.run(1000);
    b.engine.command(level(80), b.now).unwrap();
    b.run(250);
    let silent_from = b.now;
    b.answering = false;
    while b.now - silent_from < Duration::from_millis(4500) {
        b.run(1);
    }
    b.answering = true;
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Sent(80), "true, and it can be changed");
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(80), "asked for again by itself");
    b.engine.command(level(70), b.now).unwrap();
    b.run(6000);
    assert_eq!(b.engine.state().link, Link::Online);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(70));
    assert_eq!(
        b.engine.state().strips[3][Param::Level],
        Value::Reported(100),
        "its neighbour was asked with it"
    );
    assert_eq!(b.engine.state().record, Record::Sent);
}

#[test]
fn a_busy_recorder_is_back_soon_and_takes_stop_meanwhile() {
    for pause in [2000, 3100, 3500, 7000] {
        for start in (0..1100).step_by(97) {
            let mut b = recording();
            b.speed = 3.0;
            b.run(1000 + start);
            b.answering = false;
            b.run(pause);
            b.sent.clear();
            if b.engine.state().link != Link::Online {
                assert!(pause > 6000, "{pause} ms is no reason to give up");
                assert!(b.engine.command(transport(Mmc::Play), b.now).is_err());
            }
            b.engine.command(transport(Mmc::Stop), b.now).unwrap();
            b.run(2);
            assert!(b.sent.iter().any(|(_, m)| *m == [0xF0, 0x7F, DEVICE, 6, 1, 0xF7]));
            b.speed = 0.0;
            b.answering = true;
            b.run(3500);
            let state = b.engine.state();
            assert_eq!(state.link, Link::Online, "{pause} from {start}");
            assert_eq!(transport_state(state), (Motion::Stopped, true, Record::Off));
            assert_eq!(state.strip(T3)[Param::Level], Value::Reported(100), "{pause} from {start}");
        }
    }
}

#[test]
fn a_stop_that_got_lost_does_not_end_the_recording() {
    let mut b = recording();
    b.speed = 3.0;
    b.run(2000);
    b.sent.clear();
    for action in [Mmc::Stop, Mmc::Forward] {
        b.engine.command(transport(action), b.now).unwrap();
        b.run(3000);
        assert_eq!(transport_state(b.engine.state()), (Motion::Playing, true, Record::StopSent));
    }
    assert!(b.messages().iter().all(|m| m[5] != 0x11), "the mixer is not read");
    b.engine.command(transport(Mmc::Forward), b.now).unwrap();
    b.speed = 60.0;
    b.run(1500);
    assert_eq!(transport_state(b.engine.state()), (Motion::Shuttling, true, Record::Off));
}

#[test]
fn a_pressed_rec_button_never_stops_the_mixer_reads_for_good() {
    let mut b = Bench::online();
    b.engine.receive(&[0xF0, 0x7F, 0x7F, 6, 6, 0xF7], b.now);
    b.registers.insert([2, 6, 0x22], 5);
    b.run(7000);
    assert_eq!(b.engine.state().record, Record::Pressed);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(5), "read while it waits for PLAY");
    b.answering = false;
    b.run(8000);
    b.answering = true;
    b.run(3000);
    assert_eq!(b.engine.state().link, Link::Online);
    assert_eq!(b.engine.state().record, Record::Off);
}

#[test]
fn a_song_that_loads_slowly_is_still_noticed() {
    for start in (0..5600).step_by(101) {
        let mut b = Bench::online();
        b.run(start);
        let epoch = b.engine.state().epoch;
        b.answering = false;
        b.run(3100);
        b.answering = true;
        b.registers.insert([1, 0, 0], b'X');
        b.registers.insert([2, 6, 0x22], 5);
        let mut title = None;
        for _ in 0..6000 {
            b.run(1);
            let state = b.engine.state();
            if title.is_none() && state.song.as_deref() == Some("Xobias01") {
                title = Some(b.now);
                assert!(state.epoch > epoch, "from {start}");
                let old = state.strip(T3)[Param::Level] == Value::Reported(100);
                assert!(!old, "the old song's level beside the new title");
            }
        }
        assert!(title.is_some(), "from {start}");
    }
}

#[test]
fn the_end_of_timecode_alone_does_not_prove_a_stop() {
    let mut b = Bench::online();
    for i in 0..200u32 {
        let piece = (i % 8) as u8;
        b.engine.receive(&[0xF1, piece << 4 | [5, 0, 2, 0, 1, 0, 0, 6][piece as usize]], b.now);
        b.run(8);
    }
    b.answering = false;
    for _ in 0..4000 {
        b.run(1);
        let state = b.engine.state();
        assert!(!(state.motion == Motion::Stopped && state.motion_reported));
    }
}

#[test]
fn a_status_we_cannot_read_is_in_doubt() {
    let mut b = Bench::online();
    b.registers.insert([2, 0, 2], 0x42);
    b.run(7000);
    assert_eq!(b.engine.state().strip(T3)[Param::Status], Value::Sent(1));
    b.engine.command(Command::ReadTracks, b.now).unwrap();
    b.run(500);
    assert!(!b.engine.state().tracks_checked);
}

#[test]
fn the_desk_is_read_first_and_stays_current_beside_the_details() {
    let mut b = Bench::new();
    b.engine.connected(b.now);
    let all = |b: &Bench, params: &[Param]| {
        let known =
            |s: Strip, p: Param| s.address(p).is_none() || b.engine.state().strip(s)[p].get().is_some();
        Strip::all().all(|s| params.iter().all(|p| known(s, *p)))
    };
    while !all(&b, &Param::DESK) {
        b.run(1);
        assert!(b.engine.state().strip(T3)[Param::LowGain].get().is_none(), "details wait for the desk");
    }
    b.run(600);
    assert!(all(&b, &Param::ALL));
    // Whatever changes on the recorder's panel is noticed in time.
    for param in Param::ALL {
        if param == Param::Status || param == Param::Link {
            continue;
        }
        let value = *param.range().end();
        b.registers.insert(T3.address(param).unwrap().bytes(), value);
        let limit = if Param::DESK.contains(&param) { 6000 } else { 11_000 };
        b.run(limit);
        assert_eq!(b.engine.state().strip(T3)[param], Value::Reported(value), "{param}");
    }
}

#[test]
fn unanswered_details_leave_the_desk_alone() {
    let mut b = Bench::online();
    for offset in 0..5 * 128 {
        b.registers.remove(&Addr::new(2, 1, 0x20).offset(offset).bytes());
    }
    for _ in 0..40_000 {
        b.run(1);
        let state = b.engine.state();
        assert_eq!((state.link, state.motion), (Link::Online, Motion::Stopped), "{:?}", b.now);
        assert_eq!(state.strip(T3)[Param::Level], Value::Reported(100));
    }
    assert_eq!(b.engine.state().strip(T3)[Param::EqOn], Value::Sent(0), "known once, in doubt now");
    b.registers.insert([2, 6, 0x22], 5);
    b.run(60_000);
    assert_eq!(b.engine.state().strip(T3)[Param::Level], Value::Reported(5), "still refreshed, if slower");
}

#[test]
fn a_v_track_changes_only_while_the_recorder_stands_still() {
    let mut b = Bench::online();
    let take = Command::Set { strip: T3, param: Param::Take, value: 4 };
    b.engine.command(transport(Mmc::Play), b.now).unwrap();
    assert_eq!(b.engine.command(take.clone(), b.now), Err(Refusal::NotStopped));
    b.engine.command(transport(Mmc::Stop), b.now).unwrap();
    assert_eq!(
        b.engine.command(take.clone(), b.now),
        Err(Refusal::NotStopped),
        "not seen to stand still yet"
    );
    b.run(1500);
    b.engine.command(take, b.now).unwrap();
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3)[Param::Take], Value::Reported(4));
    assert_eq!(b.registers[&[2, 0, 0x12]], 4);
    let input = Command::Set { strip: Strip::Input(0), param: Param::Take, value: 4 };
    assert_eq!(b.engine.command(input, b.now), Err(Refusal::OutOfRange));
}

/// Track 5 to bus 3 and input 10 to bus 16.
fn some_routes() -> Routes {
    let mut routes = Routes::default();
    routes.set(2, Strip::Track(4), true);
    routes.set(15, Strip::Input(9), true);
    routes
}

/// Connected, with six rows or more of the routing confirmed.
fn restoring() -> Bench {
    let mut b = Bench::online();
    b.engine.command(Command::RestoreRoutes { routes: some_routes() }, b.now).unwrap();
    while b.engine.state().restoring < Some(6) {
        b.run(1);
    }
    b
}

/// Messages that write routing switches.
fn route_writes(b: &Bench) -> usize {
    let write = |m: &[u8]| m[0] == 0xF0 && m[5] == 0x12 && m[6] == 2 && (7..12).contains(&m[7]);
    b.sent.iter().filter(|(_, m)| write(m)).count()
}

#[test]
fn routing_is_restored_row_by_row() {
    let mut b = restoring();
    let route = Command::Set { strip: T3, param: Param::Route(0), value: 1 };
    assert_eq!(b.engine.command(route.clone(), b.now), Err(Refusal::Restoring));
    let again = Command::RestoreRoutes { routes: some_routes() };
    assert_eq!(b.engine.command(again, b.now), Err(Refusal::Restoring));
    b.run(6000);
    let state = b.engine.state();
    assert_eq!((state.restoring, state.routes()), (None, Some(some_routes())));
    assert!(state.notice.contains("confirmed every switch"), "{}", state.notice);
    assert_eq!(route_writes(&b), usize::from(Row::COUNT));
    b.engine.command(route, b.now).unwrap();
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3)[Param::Route(0)], Value::Reported(1));
}

#[test]
fn a_restore_needs_a_recorder_that_stands_still() {
    let mut b = Bench::online();
    let restore = Command::RestoreRoutes { routes: some_routes() };
    b.speed = 2.7;
    b.run(500);
    assert_eq!(b.engine.command(restore, b.now), Err(Refusal::NotStopped));
    b.run(1000);
    assert_eq!(route_writes(&b), 0);
}

#[test]
fn a_restore_ends_when_the_recorder_starts() {
    let mut b = restoring();
    b.speed = 2.7;
    b.run(400);
    let (state, writes) = (b.engine.state().clone(), route_writes(&b));
    assert_eq!(state.restoring, None);
    assert!(state.notice.contains("partly restored"), "{}", state.notice);
    b.run(2000);
    assert_eq!(route_writes(&b), writes);
}

#[test]
fn a_restore_ends_at_a_row_the_recorder_did_not_take() {
    let mut b = restoring();
    // It takes every row and then reports a switch that differs.
    for _ in 0..200 {
        for row in Row::all() {
            b.registers.insert(row.addr().bytes(), 1);
        }
        b.run(1);
    }
    let state = b.engine.state();
    assert_eq!(state.restoring, None);
    assert!(state.notice.contains("did not accept"), "{}", state.notice);
    assert!(route_writes(&b) < 10);
}

#[test]
fn a_restore_ends_with_the_connection_or_the_song() {
    let mut b = restoring();
    b.answering = false;
    b.run(10_000);
    b.answering = true;
    b.run(10_000);
    assert_eq!((b.engine.state().link, b.engine.state().restoring), (Link::Online, None));
    assert!(route_writes(&b) < 10, "it does not go on later");

    let mut b = restoring();
    b.run(200);
    let before = route_writes(&b);
    b.registers.insert([1, 0, 0], b'X');
    while b.engine.state().restoring.is_some() {
        assert_eq!(b.engine.state().routes(), None, "a mixture of old and new is no routing");
        b.run(1);
    }
    assert!(route_writes(&b) - before <= 4, "into the other song");
    assert!(b.engine.state().notice.contains("Another song was opened"), "{}", b.engine.state().notice);
}

/// The place of a field in the list of its algorithm.
fn field(algorithm: u8, name: &str) -> u8 {
    let fields = &Algorithm::all()[usize::from(algorithm)].fields;
    fields.iter().position(|f| f.name == name).unwrap() as u8
}

fn effect(unit: Unit, name: &str, value: i16) -> Command {
    let algorithm = if matches!(unit, Unit::Fx1 | Unit::Fx3) { 0 } else { 1 };
    Command::Effect { unit, algorithm, field: field(algorithm, name), value }
}

#[test]
fn effects_are_read_with_the_rest() {
    let b = Bench::online();
    for unit in Unit::ALL {
        let state = b.engine.state().effect(unit);
        let algorithm = Algorithm::get(state.algorithm.unwrap()).unwrap();
        assert!(algorithm.name.starts_with(&state.name), "{}", state.name);
        for (field, value) in algorithm.fields.iter().zip(&state.values) {
            assert_eq!(*value, Value::Reported(field.low.max(0)), "{unit} {}", field.name);
        }
        assert_eq!(state.values.len(), algorithm.fields.len());
        assert_eq!(state[UnitParam::Return], Value::Reported(100));
        assert_eq!(state[UnitParam::InsertSend], Value::Reported(7));
    }
}

#[test]
fn an_effect_field_is_sent_and_read_back() {
    let mut b = Bench::online();
    let gain = "EQ: Low EQ Gain";
    for value in [5, -3, -12] {
        b.engine.command(effect(Unit::Fx3, gain, value), b.now).unwrap();
    }
    let at = usize::from(field(0, gain));
    assert_eq!(b.engine.state().effect(Unit::Fx3).values[at], Value::Sent(-12));
    b.run(1000);
    assert_eq!(b.engine.state().effect(Unit::Fx3).values[at], Value::Reported(-12));
    let writes: Vec<_> = b.sent.iter().filter(|(_, m)| m.len() == 13 && m[5] == 0x12 && m[6] == 4).collect();
    assert_eq!(writes.len(), 1, "only the last one: {writes:02X?}");
    assert_eq!(writes[0].1[6..11], [4, 2, 18, 127, 116]);
    for (command, why) in [
        (effect(Unit::Fx3, gain, -13), Refusal::OutOfRange),
        (effect(Unit::Fx3, gain, 13), Refusal::OutOfRange),
        (Command::Effect { unit: Unit::Fx1, algorithm: 0, field: 26, value: 0 }, Refusal::OutOfRange),
        (Command::Effect { unit: Unit::Fx1, algorithm: 1, field: 0, value: 0 }, Refusal::OtherAlgorithm),
    ] {
        assert_eq!(b.engine.command(command, b.now), Err(why));
    }
}

#[test]
fn a_refused_effect_field_shows_what_the_recorder_kept() {
    let mut b = Bench::online();
    b.engine.command(effect(Unit::Fx1, "EQ SW", 1), b.now).unwrap();
    b.run(100);
    b.registers.insert([4, 0, 15], 0);
    b.run(1000);
    let state = b.engine.state();
    assert_eq!(state.effect(Unit::Fx1).values[0], Value::Reported(0));
    assert!(state.notice.contains("fx1"), "{}", state.notice);
}

#[test]
fn settings_of_an_effect_unit_are_sent_and_read_back() {
    let mut b = Bench::online();
    for (param, value) in [(UnitParam::Return, 90), (UnitParam::Insert, 1), (UnitParam::InsertReturn, 3)] {
        b.engine.command(Command::SetUnit { unit: Unit::Fx4, param, value }, b.now).unwrap();
    }
    b.run(1500);
    let state = b.engine.state().effect(Unit::Fx4);
    assert_eq!(state[UnitParam::Return], Value::Reported(90));
    assert_eq!(state[UnitParam::Insert], Value::Reported(1));
    assert_eq!(state[UnitParam::InsertReturn], Value::Reported(3));
    assert!(b.sent.iter().any(|(_, m)| m[..] == [0xBE, 68, 90]), "its own controller");
    let bad = Command::SetUnit { unit: Unit::Fx4, param: UnitParam::Insert, value: 2 };
    assert_eq!(b.engine.command(bad, b.now), Err(Refusal::OutOfRange));
    // Turned on the recorder itself.
    b.engine.receive(&[0xBB, 68, 12], b.now);
    assert_eq!(b.engine.state().effect(Unit::Fx1)[UnitParam::Return], Value::Reported(12));
}

#[test]
fn loading_an_algorithm_or_a_patch_needs_a_yes_and_reads_the_unit_again() {
    let mut b = Bench::online();
    let algorithm = |unit, number, confirmed| Command::Algorithm { unit, number, confirmed };
    let patch = |number, confirmed| Command::Patch { unit: Unit::Fx2, number, confirmed };
    for (command, why) in [
        (algorithm(Unit::Fx1, 35, false), Refusal::NeedsConfirmation),
        (algorithm(Unit::Fx2, 35, true), Refusal::OtherUnit),
        (algorithm(Unit::Fx1, 36, true), Refusal::OutOfRange),
        (patch(12, false), Refusal::NeedsConfirmation),
        (patch(210, true), Refusal::OutOfRange),
    ] {
        assert_eq!(b.engine.command(command.clone(), b.now), Err(why), "{command:?}");
    }
    assert!(b.messages().is_empty());
    b.engine.command(effect(Unit::Fx1, "EQ SW", 1), b.now).unwrap();
    b.engine.command(algorithm(Unit::Fx1, 14, true), b.now).unwrap();
    assert_eq!(b.engine.state().effect(Unit::Fx1).algorithm, None, "not the old one any more");
    b.run(1000);
    let state = b.engine.state().effect(Unit::Fx1);
    assert_eq!((state.algorithm, &state.name[..]), (Some(14), "Stereo Phase"));
    assert_eq!(b.registers[&[4, 0, 15]], 0, "the change for the old algorithm is dropped");
    b.engine.command(patch(307, true), b.now).unwrap();
    b.run(1000);
    let state = b.engine.state().effect(Unit::Fx2);
    assert_eq!((state.algorithm, &state.name[..]), (Some(7), "Patch 7"));
    let sent: Vec<_> =
        b.sent.iter().map(|(_, m)| &m[..]).filter(|m| m[0] & 0xEF < 0xC0 || m.len() == 2).collect();
    assert_eq!(sent, [&[0xB1, 0, 0][..], &[0xB1, 32, 3], &[0xC1, 7]]);
}

#[test]
fn another_algorithm_chosen_on_the_recorder_drops_unsent_changes() {
    let mut b = Bench::online();
    b.run(50);
    // The answer to an earlier question arrives after the change is made.
    let mut other = vec![0, 14];
    other.extend(b"Stereo Phase");
    other.resize(108, 0);
    b.engine.command(effect(Unit::Fx1, "EQ SW", 1), b.now).unwrap();
    b.engine.receive(&dt1(DEVICE, Unit::Fx1.addr(), &other), b.now);
    for (at, value) in other.iter().enumerate() {
        b.registers.insert([4, 0, at as u8], *value);
    }
    b.run(1500);
    let written = b.sent.iter().any(|(_, m)| m.len() > 6 && m[5] == 0x12 && m[6] == 4);
    assert!(!written, "{:02X?}", b.messages());
    assert_eq!(b.engine.state().effect(Unit::Fx1).algorithm, Some(14));
    assert_eq!(b.engine.command(effect(Unit::Fx1, "EQ SW", 1), b.now), Err(Refusal::OtherAlgorithm));
}

#[test]
fn a_missing_effect_unit_does_not_count_as_a_silent_recorder() {
    let mut b = Bench::new();
    b.missing = vec![Unit::Fx3, Unit::Fx4];
    b.engine.connected(b.now);
    for _ in 0..40 {
        b.run(500);
        assert_ne!(b.engine.state().link, Link::Silent);
    }
    let state = b.engine.state();
    assert_eq!(state.link, Link::Online);
    let silent = Unit::ALL.map(|u| state.effect(u).silent);
    assert_eq!(silent, [false, false, true, true]);
    assert_eq!(b.engine.command(effect(Unit::Fx3, "EQ SW", 1), b.now), Err(Refusal::ValueUnknown));
    // It costs nothing further while the recorder plays.
    b.sent.clear();
    b.speed = 2.7;
    b.run(70_000);
    let asked = |b: &Bench| b.sent.iter().filter(|(_, m)| m.len() == 14 && m[6] == 4 && m[7] >= 2).count();
    assert_eq!(asked(&b), 0);
    // And it is found when it is there again.
    b.speed = 0.0;
    b.missing.clear();
    b.run(12_000);
    assert_eq!(b.engine.state().effect(Unit::Fx4).algorithm, Some(1));
}

#[test]
fn a_unit_lent_to_its_partner_comes_back_with_another_algorithm() {
    let mut b = Bench::online();
    b.engine.command(Command::Algorithm { unit: Unit::Fx1, number: 35, confirmed: true }, b.now).unwrap();
    b.missing = vec![];
    b.run(1000);
    b.missing = vec![Unit::Fx2];
    b.run(25_000);
    assert!(b.engine.state().effect(Unit::Fx2).silent);
    b.missing.clear();
    b.engine.command(Command::Algorithm { unit: Unit::Fx1, number: 0, confirmed: true }, b.now).unwrap();
    b.run(2000);
    assert_eq!(b.engine.state().effect(Unit::Fx2).algorithm, Some(1));
}

/// As seen on the real recorder: see HARDWARE.md.
#[test]
fn eq_and_sends_of_a_linked_pair_belong_to_its_odd_strip() {
    let mut b = Bench::new();
    for n in [8, 9, 24, 25] {
        b.registers.insert(Param::Link.base().offset(n).bytes(), 1);
    }
    b.registers.insert(EQ_MODE.bytes(), 0);
    b.start();
    let set = |strip, param: &str| Command::Set { strip, param: param.parse().unwrap(), value: 1 };
    for (strip, param, why) in [
        (Strip::Track(9), "low_gain", Some(Refusal::Linked)),
        (Strip::Track(9), "eq_on", Some(Refusal::Linked)),
        (Strip::Input(9), "aux_switch", Some(Refusal::Linked)),
        (Strip::Track(8), "mid_q", Some(Refusal::TwoBands)),
        (Strip::Track(8), "link", Some(Refusal::OnRecorder)),
        (Strip::Track(8), "low_gain", None),
        (Strip::Input(8), "aux_switch", None),
        (Strip::Track(9), "level", None),
        (Strip::Track(1), "low_gain", None),
        (Strip::Track(1), "insert1_mode", None),
    ] {
        assert_eq!(b.engine.command(set(strip, param), b.now).err(), why, "{strip} {param}");
    }
    // Unlinked on the recorder, the even strip has its own again.
    for n in [8, 9] {
        b.registers.insert(Param::Link.base().offset(n).bytes(), 0);
    }
    b.run(11_000);
    b.engine.command(set(Strip::Track(9), "low_gain"), b.now).unwrap();
}

/// What someone does at the recorder: it loads another algorithm.
fn load_on_panel(b: &mut Bench, number: u8) {
    let algorithm = &Algorithm::all()[usize::from(number)];
    (0..108).for_each(|at| _ = b.registers.insert([4, 0, at], 0));
    b.registers.insert([4, 0, 1], number);
    for (i, c) in format!("{:<12}", algorithm.name).bytes().take(12).enumerate() {
        b.registers.insert([4, 0, 2 + i as u8], c);
    }
}

#[test]
fn a_field_is_never_written_into_an_algorithm_chosen_meanwhile() {
    for wait in (0..10_000).step_by(700) {
        let mut b = Bench::online();
        b.run(3000 + wait);
        load_on_panel(&mut b, 14);
        b.run(200);
        if b.engine.command(effect(Unit::Fx1, "EQ SW", 1), b.now).is_ok() {
            b.run(1000);
            let notice = &b.engine.state().notice;
            assert!(notice.contains("another effect"), "{notice}");
        }
        b.run(2000);
        assert_eq!(b.registers[&[4, 0, 15]], 0, "after {wait} ms");
        assert_eq!(b.engine.state().effect(Unit::Fx1).algorithm, Some(14));
    }
}

#[test]
fn a_neighbour_changed_on_the_recorder_keeps_its_value() {
    let mut b = Bench::online();
    b.engine.command(Command::Algorithm { unit: Unit::Fx1, number: 35, confirmed: true }, b.now).unwrap();
    b.run(3000);
    let set = |name, value| Command::Effect { unit: Unit::Fx1, algorithm: 35, field: field(35, name), value };
    // Both in the bytes 26 and 27.
    b.registers.insert([4, 0, 27], 1);
    b.engine.command(set("EQ: Input Gain", -5), b.now).unwrap();
    b.run(1500);
    assert_eq!((b.registers[&[4, 0, 26]], b.registers[&[4, 0, 27]]), (0x7B, 1));
    let value = |b: &Bench, name| b.engine.state().effect(Unit::Fx1).values[usize::from(field(35, name))];
    assert_eq!(value(&b, "EQ: Input Gain"), Value::Reported(-5));
    assert_eq!(value(&b, "EQ: Low EQ Type"), Value::Reported(1));
}

#[test]
fn a_turned_effect_knob_follows_the_hand() {
    let mut b = Bench::online();
    b.run(1000);
    b.sent.clear();
    for value in 0..100 {
        b.engine.command(effect(Unit::Fx1, "Reverb: Effect Level", value), b.now).unwrap();
        b.run(20);
    }
    let writes = b.sent.iter().filter(|(_, m)| m[5] == 0x12 && m[6] == 4).count();
    assert!(writes >= 40, "{writes} writes in two seconds");
    b.run(1000);
    let at = usize::from(field(0, "Reverb: Effect Level"));
    assert_eq!(b.engine.state().effect(Unit::Fx1).values[at], Value::Reported(99));
}

/// Runs until this address is asked for, with the answer still on its way.
fn until_asked(b: &mut Bench, addr: [u8; 3]) {
    b.delay = Duration::from_millis(45);
    let from = b.sent.len();
    while !b.sent[from..].iter().any(|(_, m)| m.len() > 8 && m[5] == 0x11 && m[6..9] == addr) {
        b.run(1);
    }
}

#[test]
fn an_answer_asked_for_before_a_change_does_not_undo_it() {
    let mut b = Bench::online();
    until_asked(&mut b, UnitParam::Return.address(Unit::Fx1).bytes());
    let level = Command::SetUnit { unit: Unit::Fx1, param: UnitParam::Return, value: 90 };
    b.engine.command(level, b.now).unwrap();
    for _ in 0..1500 {
        b.run(1);
        assert_eq!(b.engine.state().effect(Unit::Fx1).return_level.get(), Some(90));
    }

    // The same for a knob that is being turned, so that nothing is read first.
    let at = usize::from(field(0, "Reverb: Effect Level"));
    let mut b = Bench::online();
    b.delay = Duration::from_millis(45);
    let (mut value, mut late) = (0, 0);
    while late < 5 {
        let from = b.sent.len();
        b.run(1);
        let asked = b.sent[from..].iter().any(|(_, m)| m.len() > 8 && m[5..9] == [0x11, 4, 0, 0]);
        late += u8::from(asked);
        if asked || b.now.as_millis().is_multiple_of(700) {
            value = (value + 1) % 100;
            b.engine.command(effect(Unit::Fx1, "Reverb: Effect Level", value), b.now).unwrap();
        }
        assert_eq!(b.engine.state().effect(Unit::Fx1).values[at].get(), Some(value));
    }
    b.run(1500);
    assert_eq!(b.engine.state().effect(Unit::Fx1).values[at], Value::Reported(value));
}

#[test]
fn an_answer_asked_for_before_a_load_does_not_bring_the_old_effect_back() {
    let mut b = Bench::online();
    until_asked(&mut b, Unit::Fx1.addr().bytes());
    b.engine.command(Command::Algorithm { unit: Unit::Fx1, number: 35, confirmed: true }, b.now).unwrap();
    while b.engine.state().effect(Unit::Fx1).algorithm != Some(35) {
        b.run(1);
        assert_ne!(b.engine.state().effect(Unit::Fx1).algorithm, Some(0));
    }
}

#[test]
fn a_unit_lent_to_its_partner_does_not_go_on_showing_its_old_effect() {
    let mut b = Bench::online();
    // It was just read, so its next turn is seconds away.
    until_asked(&mut b, Unit::Fx2.addr().bytes());
    b.run(100);
    b.engine.command(Command::Algorithm { unit: Unit::Fx1, number: 35, confirmed: true }, b.now).unwrap();
    b.missing = vec![Unit::Fx2];
    while b.engine.state().effect(Unit::Fx1).algorithm != Some(35) {
        b.run(1);
    }
    let known = b.now;
    until_asked(&mut b, Unit::Fx2.addr().bytes());
    assert!(b.now - known < Duration::from_millis(200), "{:?}", b.now - known);
    b.run(5000);
    assert!(b.engine.state().effect(Unit::Fx2).silent);
}

#[test]
fn nothing_for_a_recorder_at_rest_leaves_after_play() {
    let mut b = Bench::online();
    b.run(1500);
    b.sent.clear();
    let play = Command::Transport { action: Mmc::Play, confirmed: false };
    let load = |number| Command::Algorithm { unit: Unit::Fx1, number, confirmed: true };
    b.engine.command(Command::Set { strip: T3, param: Param::Take, value: 4 }, b.now).unwrap();
    b.engine.command(load(14), b.now).unwrap();
    b.engine.command(play, b.now).unwrap();
    b.speed = 2.756;
    b.run(2000);
    let reads = |m: &[u8]| m[1] == 0x41 && (m[5] == 0x11 || m[6] == 5);
    let written: Vec<_> = b.sent.iter().filter(|(_, m)| !reads(m)).collect();
    assert_eq!(written.len(), 1, "only Play: {written:02X?}");
    assert_eq!(b.engine.state().strip(T3)[Param::Take], Value::Reported(0));
    assert_eq!(b.engine.state().effect(Unit::Fx1).algorithm, Some(0));
    assert_eq!(b.engine.command(load(14), b.now), Err(Refusal::NotStopped));
    let patch = Command::Patch { unit: Unit::Fx1, number: 3, confirmed: true };
    assert_eq!(b.engine.command(patch, b.now), Err(Refusal::NotStopped));
}

#[test]
fn unit_settings_without_an_answer_are_in_doubt() {
    let mut b = Bench::online();
    for unit in Unit::ALL {
        b.registers.remove(&UnitParam::Return.address(unit).bytes());
        b.registers.remove(&UnitParam::Insert.address(unit).bytes());
    }
    b.run(30_000);
    let fx1 = b.engine.state().effect(Unit::Fx1);
    assert_eq!((fx1.return_level, fx1.insert), (Value::Sent(100), Value::Sent(0)));
    assert_eq!(b.engine.state().link, Link::Online);
}

#[test]
fn a_field_outside_its_range_is_not_taken_for_confirmed() {
    let mut b = Bench::online();
    let at = field(0, "EQ: Low EQ Frequency");
    let pair = Algorithm::all()[0].fields[usize::from(at)].pair();
    b.registers.insert([4, 0, pair], 0);
    b.registers.insert([4, 0, pair + 1], 0);
    b.run(12_000);
    assert_eq!(b.engine.state().effect(Unit::Fx1).values[usize::from(at)], Value::Sent(0));
}

#[test]
fn another_song_brings_its_own_effects() {
    let mut b = Bench::online();
    b.registers.insert([1, 0, 0], b'X');
    b.missing = Unit::ALL.to_vec();
    while b.engine.state().song.as_deref().is_none_or(|s| !s.starts_with('X')) {
        b.run(1);
    }
    assert!(b.engine.state().effects.iter().all(|e| e.algorithm.is_none() && e.values.is_empty()));
}

#[test]
fn a_restored_row_is_compared_on_every_strip() {
    let mut b = restoring();
    b.run(40);
    // The last strip of every row of inputs keeps its switch on.
    let mut refused = false;
    for _ in 0..5000 {
        b.run(1);
        for bus in 0..16 {
            let last = Strip::Input(9).address(Param::Route(bus)).unwrap().bytes();
            b.registers.insert(last, 1);
        }
        refused |= b.engine.state().notice.contains("did not accept");
    }
    assert!(refused, "{}", b.engine.state().notice);
}
