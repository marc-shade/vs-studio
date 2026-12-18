//! Names, waveforms and edits, against a recorder that behaves as the real one.
mod common;
use common::Bench;
use std::time::Duration;
use vs_engine::{Command, EditStatus, Link, Refusal};
use vs_proto::*;

fn take(text: &str) -> VTrack {
    text.parse().unwrap()
}

fn copy() -> Edit {
    Edit::Copy { from: take("t1v1"), span: Span { start: 0, end: 1000 }, to: take("t2v1"), at: 50 }
}

fn edit(b: &mut Bench, edit: Edit) -> Result<u64, Refusal> {
    b.engine.command(Command::Edit { edit, confirmed: true }, b.now)
}

fn status(b: &Bench) -> EditStatus {
    b.engine.state().audio.edit.as_ref().unwrap().status
}

fn wave(b: &mut Bench, start: u32, step: u16, points: u16) -> Result<u64, Refusal> {
    let read = AudioRead::Wave { take: take("t1v1"), start, step, points };
    b.engine.command(Command::Audio(read), b.now)
}

#[test]
fn names_and_counts_arrive_with_and_without_a_closing_message() {
    for closes in [true, false] {
        let mut b = Bench::online();
        b.closes = closes;
        for read in [AudioRead::Name { take: take("t16v16") }, AudioRead::Events { take: take("t1v3") }] {
            b.engine.command(Command::Audio(read), b.now).unwrap();
        }
        b.run(400);
        let audio = &b.engine.state().audio;
        assert_eq!(audio.names[&take("t16v16")], "Take 255");
        assert_eq!(audio.events[&take("t1v3")], 130);
    }
}

#[test]
fn a_long_waveform_comes_in_pieces_while_the_desk_stays_alive() {
    for closes in [true, false] {
        let mut b = Bench::online();
        b.closes = closes;
        wave(&mut b, 1280, 10, 1400).unwrap();
        b.run(8000);
        let state = b.engine.state();
        let wave = state.audio.wave.as_ref().unwrap();
        let expected: Vec<u8> = (0..1400).map(|i| ((128 + i) % 128) as u8).collect();
        assert_eq!((wave.points.clone(), wave.failed), (expected, false));
        assert_eq!(state.link, Link::Online);
        let lengths = b.sent.iter().filter(|(_, m)| m.len() > 20 && m[6] == 5 && m[9] == 0x0A);
        // No question keeps the recorder busy for long.
        let most = lengths.map(|(_, m)| m[16..20].iter().fold(0, |n, b| n * 128 + u32::from(*b))).max();
        assert!(most.unwrap() <= 2048);
        let positions = b.sent.iter().filter(|(_, m)| m.len() == 12 && m[6] == 5).count();
        assert!(positions >= 20, "{positions} positions in 8 s");
    }
}

#[test]
fn a_waveform_that_was_scrolled_away_does_not_mix_with_the_new_one() {
    let mut b = Bench::online();
    wave(&mut b, 0, 10, 600).unwrap();
    while !b.engine.state().audio.wave.as_ref().unwrap().points.is_empty() || b.now < Duration::from_secs(1) {
        b.run(1);
    }
    b.run(237);
    wave(&mut b, 500, 100, 64).unwrap();
    b.run(3000);
    let points = &b.engine.state().audio.wave.as_ref().unwrap().points;
    assert_eq!(*points, (5..69).collect::<Vec<u8>>());
}

#[test]
fn a_lost_packet_is_never_shown_as_audio() {
    let mut b = Bench::online();
    b.lost_packets = vec![0];
    wave(&mut b, 0, 10, 64).unwrap();
    b.run(9000);
    let state = b.engine.state();
    let wave = state.audio.wave.as_ref().unwrap();
    assert!(wave.failed && wave.points.is_empty());
    assert_eq!(state.link, Link::Online);
}

#[test]
fn an_edit_is_sent_once_and_reads_names_again() {
    let mut b = Bench::online();
    b.engine.command(Command::Audio(AudioRead::Name { take: take("t2v1") }), b.now).unwrap();
    b.run(300);
    wave(&mut b, 0, 1, 10).unwrap();
    let number = edit(&mut b, copy()).unwrap();
    assert_eq!(status(&b), EditStatus::Waiting);
    assert_eq!(edit(&mut b, Edit::Undo), Err(Refusal::Editing));
    assert_eq!(b.engine.command(Command::Record { tracks: 1 }, b.now), Err(Refusal::Editing));
    b.sent.clear();
    b.run(2000);
    let state = b.engine.state();
    assert_eq!(b.edits, [copy().message().unwrap()]);
    assert_eq!((status(&b), state.audio.edit.as_ref().unwrap().number), (EditStatus::Confirmed, number));
    assert_eq!(state.audio.wave, None, "the picture is out of date");
    let name = remote(0x10, &AudioRead::Name { take: take("t2v1") }.message().unwrap());
    assert!(b.sent.iter().any(|(_, m)| *m == name));
}

#[test]
fn edits_need_a_yes_a_recorder_at_rest_and_sensible_values() {
    let mut b = Bench::online();
    let ask = Command::Edit { edit: copy(), confirmed: false };
    assert_eq!(b.engine.command(ask, b.now), Err(Refusal::NeedsConfirmation));
    let empty = Span { start: 7, end: 7 };
    let t = take("t1v1");
    for bad in [
        Edit::Cut { take: t, span: empty },
        Edit::Copy { from: t, span: Span { start: 0, end: 10 }, to: t, at: MAX_BLOCK },
        Edit::Swap { a: t, b: t },
        Edit::Rename { take: t, name: "seventeen letters".into() },
        Edit::Rename { take: t, name: "Gitarre ü".into() },
    ] {
        assert_eq!(edit(&mut b, bad), Err(Refusal::OutOfRange));
    }
    assert_eq!(wave(&mut b, MAX_BLOCK - 10, 1, 64), Err(Refusal::OutOfRange));
    b.speed = 2.756;
    b.run(1000);
    assert_eq!(edit(&mut b, copy()), Err(Refusal::NotStopped));
    assert_eq!(wave(&mut b, 0, 1, 64), Err(Refusal::NotStopped));
    assert!(b.edits.is_empty());
}

/// PLAY pressed on the recorder just when the edit is asked for.
#[test]
fn a_recorder_that_starts_to_run_gets_no_edit() {
    let mut b = Bench::online();
    b.run(500);
    edit(&mut b, copy()).unwrap();
    b.speed = 2.756;
    b.run(4000);
    assert!(b.edits.is_empty());
    assert_eq!(status(&b), EditStatus::NotSent);
}

#[test]
fn an_edit_also_reaches_a_recorder_that_closes_nothing() {
    let mut b = Bench::online();
    b.closes = false;
    b.run(1500);
    for _ in 0..5 {
        edit(&mut b, copy()).unwrap();
        b.run(1500);
        assert_eq!(status(&b), EditStatus::Confirmed);
    }
    assert_eq!(b.engine.state().link, Link::Online);
}

#[test]
fn a_recording_takes_the_picture_of_the_old_audio_away() {
    let mut b = Bench::online();
    b.engine.command(Command::Audio(AudioRead::Events { take: take("t1v1") }), b.now).unwrap();
    wave(&mut b, 0, 10, 64).unwrap();
    b.run(1500);
    assert!(b.engine.state().audio.wave.as_ref().is_some_and(|w| w.points.len() == 64));
    b.arm(1);
    b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
    b.run(10);
    assert_eq!((&b.engine.state().audio.wave, b.engine.state().audio.events.len()), (&None, 0));
}

/// The "complete" that closes a position must not pass for the edit's.
#[test]
fn only_the_recorders_own_word_confirms_an_edit() {
    let mut b = Bench::online();
    b.edit_answer.clear();
    b.delay = Duration::from_millis(40);
    edit(&mut b, copy()).unwrap();
    b.run(2000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Sent, 1));
    // Late answers to questions from before.
    for data in [&[0x42, 0, 0, 0, 0, 0, 0, 0, 0][..], &[0x40]] {
        b.engine.receive(&remote(0x10, data), b.now);
    }
    b.run(100);
    assert_eq!(status(&b), EditStatus::Sent);
    b.run(15_000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Unanswered, 1), "never sent twice");
    assert!(b.engine.state().notice.contains("did not confirm") || b.engine.state().link == Link::Online);
    b.edit_answer = vec![0x40];
    edit(&mut b, Edit::Undo).unwrap();
    b.run(2000);
    assert_eq!(status(&b), EditStatus::Confirmed);
}

#[test]
fn the_recorders_refusals_are_told_apart() {
    for (code, words) in [(1, "busy"), (5, "protected"), (4, "declined")] {
        let mut b = Bench::online();
        b.edit_answer = vec![0x41, code];
        edit(&mut b, copy()).unwrap();
        b.run(1000);
        assert_eq!(status(&b), EditStatus::Refused(code));
        let notice = &b.engine.state().notice;
        assert!(notice.contains(words) && notice.contains("Nothing was changed"), "{notice}");
    }
}

#[test]
fn another_song_takes_its_names_and_picture_away() {
    let mut b = Bench::online();
    b.engine.command(Command::Audio(AudioRead::Name { take: take("t1v1") }), b.now).unwrap();
    wave(&mut b, 0, 10, 4096).unwrap();
    b.run(1000);
    assert!(b.engine.state().audio.wave.is_some() && !b.engine.state().audio.names.is_empty());
    b.registers.insert([1, 0, 0], b'X');
    b.run(3000);
    let audio = &b.engine.state().audio;
    assert!(audio.wave.is_none() && audio.names.is_empty());
}

#[test]
fn a_pulled_cable_leaves_an_edit_unconfirmed() {
    let mut b = Bench::online();
    b.edit_answer.clear();
    edit(&mut b, copy()).unwrap();
    b.run(1000);
    b.engine.lost("The MIDI interface was unplugged.");
    assert_eq!(status(&b), EditStatus::Unanswered);
}
