mod common;
use common::{Bench, DEVICE};
use std::time::Duration;
use vs_engine::{Command, Link, Motion, Refusal, Value};
use vs_proto::{Addr, Mmc, Param, Strip, TrackStatus, dt1};

const T3: Strip = Strip::Track(2);

fn level(value: u8) -> Command {
    Command::Set {
        strip: T3,
        param: Param::Level,
        value,
    }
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
    assert_eq!(
        (state.link, state.song.as_deref()),
        (Link::Online, Some("Tobias01"))
    );
    assert_eq!(state.meters_on, Value::Reported(0));
    for strip in Strip::all() {
        for param in Param::ALL
            .into_iter()
            .filter(|p| strip.address(*p).is_some())
        {
            assert!(
                matches!(state.strip(strip).get(param), Value::Reported(_)),
                "{strip} {param:?}"
            );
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
    assert!(
        drags
            .windows(2)
            .all(|w| w[1].0 - w[0].0 >= Duration::from_millis(5))
    );
}

#[test]
fn a_change_is_read_back_once_after_it_settles() {
    let mut b = Bench::online();
    b.engine.command(level(90), b.now).unwrap();
    b.run(200);
    assert_eq!(b.engine.state().strip(T3).level, Value::Sent(90));
    b.run(1800);
    assert_eq!(b.engine.state().strip(T3).level, Value::Reported(90));
    assert_eq!(
        b.messages().len(),
        2,
        "one change and one read: {:02X?}",
        b.messages()
    );
}

#[test]
fn an_older_reply_does_not_pull_the_fader_back() {
    let mut b = Bench::online();
    b.delay = Duration::from_millis(200);
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    for _ in 0..40 {
        b.run(50);
        b.engine.command(level(17), b.now).unwrap();
        assert_eq!(b.engine.state().strip(T3).level.get(), Some(17));
    }
    b.run(1000);
    assert_eq!(b.engine.state().strip(T3).level, Value::Reported(17));
}

#[test]
fn a_refused_change_shows_what_the_recorder_kept() {
    let mut b = Bench::online();
    b.engine
        .command(
            Command::Track {
                track: 2,
                status: TrackStatus::Arm,
            },
            b.now,
        )
        .unwrap();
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
    assert_eq!(
        b.engine.state().link,
        Link::Online,
        "found again without help"
    );
}

#[test]
fn a_recorder_switched_off_turns_silent_and_comes_back() {
    let mut b = Bench::online();
    b.answering = false;
    b.run(5000);
    assert_eq!(b.engine.state().link, Link::Silent);
    assert_eq!(
        b.engine.command(level(1), b.now),
        Err(Refusal::NotConnected)
    );
    b.registers.insert([2, 6, 0x22], 55);
    b.answering = true;
    b.run(8000);
    assert_eq!(b.engine.state().strip(T3).level, Value::Reported(55));
}

#[test]
fn losing_the_port_forgets_values_and_unsent_messages() {
    let mut b = Bench::online();
    b.engine.command(level(3), b.now).unwrap();
    b.engine
        .command(
            Command::Transport {
                action: Mmc::Play,
                confirmed: false,
            },
            b.now,
        )
        .unwrap();
    b.engine.lost("The MIDI cable was unplugged.");
    assert_eq!(b.engine.state().strip(T3).level, Value::Unknown);
    b.run(100);
    assert!(b.sent.is_empty(), "sent after the loss: {:02X?}", b.sent);
    b.engine.connected(b.now);
    b.run(2000);
    assert!(
        b.messages().iter().all(|m| m[1] == 0x7E || m[5] == 0x11),
        "only reads on return"
    );
    assert_eq!(b.engine.state().strip(T3).level, Value::Reported(100));
}

#[test]
fn unsafe_or_impossible_commands_send_nothing() {
    let mut b = Bench::online();
    let transport = |action| Command::Transport {
        action,
        confirmed: false,
    };
    let set = |strip, param, value| Command::Set {
        strip,
        param,
        value,
    };
    for (command, why) in [
        (transport(Mmc::Record), Refusal::NeedsConfirmation),
        (transport(Mmc::Store(0)), Refusal::NeedsConfirmation),
        (transport(Mmc::Recall(8)), Refusal::OutOfRange),
        (set(Strip::Input(0), Param::Status, 2), Refusal::OutOfRange),
        (set(T3, Param::Status, 2), Refusal::OutOfRange),
        (set(T3, Param::Pan, 0), Refusal::OutOfRange),
        (set(T3, Param::FaderGroup, 9), Refusal::OutOfRange),
        (
            Command::Track {
                track: 16,
                status: TrackStatus::Arm,
            },
            Refusal::OutOfRange,
        ),
    ] {
        assert_eq!(b.engine.command(command, b.now), Err(why), "{command:?}");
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
    assert_eq!(
        b.engine.command(level(1), b.now),
        Err(Refusal::ValueUnknown)
    );
}

#[test]
fn parameter_writes_keep_thirty_milliseconds_apart() {
    let mut b = Bench::online();
    for strip in Strip::all() {
        b.engine
            .command(
                Command::Set {
                    strip,
                    param: Param::Solo,
                    value: 1,
                },
                b.now,
            )
            .unwrap();
    }
    b.run(1000);
    let writes: Vec<_> = b
        .sent
        .iter()
        .filter(|(_, m)| m[0] == 0xF0 && m[5] == 0x12 && m[6] == 2)
        .collect();
    assert_eq!(writes.len(), 26);
    assert!(
        writes
            .windows(2)
            .all(|w| w[1].0 - w[0].0 >= Duration::from_millis(30))
    );
    b.run(3000);
    assert!(Strip::all().all(|s| b.engine.state().strip(s).solo == Value::Reported(1)));
}

#[test]
fn motion_follows_the_position_when_the_recorder_sends_no_clock() {
    let mut b = Bench::online();
    assert_eq!(b.engine.state().motion, Motion::Stopped);
    b.speed = 3.0; // 48 kHz is three blocks a millisecond.
    b.run(1000);
    assert_eq!(
        b.engine.state().motion,
        Motion::Playing,
        "started from the recorder's panel"
    );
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

#[test]
fn recording_stays_recording_while_the_position_advances() {
    let mut b = Bench::online();
    b.engine
        .command(
            Command::Transport {
                action: Mmc::Record,
                confirmed: true,
            },
            b.now,
        )
        .unwrap();
    b.speed = 3.0;
    b.run(3000);
    assert_eq!(b.engine.state().motion, Motion::Recording);
    b.speed = 0.0;
    b.run(1500);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
}

#[test]
fn timecode_replaces_position_requests_and_its_end_means_stopped() {
    let mut b = Bench::online();
    for i in 0..400u32 {
        let piece = (i % 8) as u8;
        b.engine.receive(
            &[0xF1, piece << 4 | [5, 0, 2, 0, 1, 0, 0, 6][piece as usize]],
            b.now,
        );
        b.run(8);
    }
    let asked = b
        .sent
        .iter()
        .filter(|(at, _)| *at > b.now - Duration::from_secs(2))
        .count();
    assert_eq!(asked, 0, "position requests beside timecode");
    assert_eq!(b.engine.state().motion, Motion::Playing);
    assert_eq!(
        b.engine.state().timecode.unwrap().to_string(),
        "00:01:02:05"
    );
    b.run(400);
    assert_eq!(b.engine.state().motion, Motion::Stopped);
}

#[test]
fn broken_meter_data_is_not_drawn() {
    let mut b = Bench::online();
    b.engine
        .command(Command::Meters { on: true }, b.now)
        .unwrap();
    b.run(1000);
    assert_eq!(b.engine.state().meters_on, Value::Reported(1));
    // A lost byte shifts the pairs: 55 and up are not levels, 26 and up not strips.
    b.engine
        .receive(&[0xAF, 0, 20, 3, 100, 26, 5, 100, 4], b.now);
    let meters: Vec<_> = b.engine.state().strips.iter().map(|s| s.meter).collect();
    assert_eq!((meters[0], meters[3]), (Some(20), None));
    assert_eq!(meters.iter().flatten().count(), 1);
    b.engine
        .command(Command::Meters { on: false }, b.now)
        .unwrap();
    b.engine.receive(&[0xAF, 0, 20], b.now);
    assert_eq!(b.engine.state().strips[0].meter, None);
}

#[test]
fn another_kind_of_device_is_not_driven() {
    let mut b = Bench::new();
    b.answering = false;
    b.engine.connected(b.now);
    b.run(5);
    b.engine.receive(
        &[
            0xF0, 0x7E, 0x10, 6, 2, 0x41, 0x14, 1, 0, 0, 0, 0, 0, 1, 0xF7,
        ],
        b.now,
    );
    b.run(1000);
    assert_eq!(b.engine.state().link, Link::Silent);
    assert!(b.engine.state().notice.contains("VS-1680"));
    assert_eq!(b.sent.len(), 1);
}

#[test]
fn a_damaged_reply_is_asked_for_again() {
    let mut b = Bench::online();
    b.answering = false;
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    b.run(5);
    let mut bad = dt1(DEVICE, Addr::new(0, 6, 0x55), &[1]);
    bad[9] ^= 1;
    b.engine.receive(&bad, b.now);
    assert_eq!(b.engine.state().meters_on, Value::Reported(0));
    b.answering = true;
    b.run(4000);
    assert_eq!(b.engine.state().link, Link::Online);
}

#[test]
fn one_unanswered_question_does_not_end_the_connection() {
    let mut b = Bench::new();
    b.registers.remove(&[1, 0, 0x0C]);
    b.engine.connected(b.now);
    b.run(12_000);
    let state = b.engine.state();
    assert_eq!(state.link, Link::Online);
    assert!(matches!(
        state.strip(Strip::Input(9)).fader_group,
        Value::Reported(0)
    ));
}
