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
    // Whoever looks later can tell that the audio moved, also after a rename.
    assert_eq!(state.audio.moved, 1);
    edit(&mut b, Edit::Rename { take: take("t2v1"), name: "Other".into() }).unwrap();
    b.run(2000);
    assert_eq!((status(&b), b.engine.state().audio.moved), (EditStatus::Confirmed, 1));
    // One that is not sent moved nothing.
    b.speed = 2.756;
    edit(&mut b, copy()).unwrap();
    b.run(4000);
    assert_eq!((status(&b), b.engine.state().audio.moved), (EditStatus::NotSent, 1));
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
    let mut b = Bench::new();
    b.closes = false;
    b.start();
    b.run(1500);
    for _ in 0..5 {
        edit(&mut b, copy()).unwrap();
        b.run(1500);
        assert_eq!(status(&b), EditStatus::Confirmed);
    }
    assert_eq!(b.engine.state().link, Link::Online);
}

/// What it closes is learned for each kind of answer.
#[test]
fn an_edit_reaches_a_recorder_that_closes_only_its_waveforms() {
    let mut b = Bench::new();
    b.closes_waves_only = true;
    b.start();
    b.run(1500);
    wave(&mut b, 0, 10, 64).unwrap();
    b.run(1500);
    assert!(b.engine.state().audio.wave.as_ref().is_some_and(|w| w.points.len() == 64));
    for _ in 0..3 {
        edit(&mut b, copy()).unwrap();
        b.run(2000);
        assert_eq!(status(&b), EditStatus::Confirmed);
    }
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
    for data in [&[0x42, 0, 0, 0, 0, 0, 0, 0, 0][..], &[0x40], &[0x43, 0, 0, 0, 0, 50], &[0x40]] {
        b.engine.receive(&remote(0x10, data), b.now);
        b.run(100);
        assert_eq!(status(&b), EditStatus::Sent, "after {data:02X?}");
    }
    b.run(15_000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Unanswered, 1), "never sent twice");
    assert!(b.engine.state().notice.contains("did not confirm"), "{}", b.engine.state().notice);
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

fn is_position(message: &[u8]) -> bool {
    message == remote(0x10, &[4])
}

fn is_song(message: &[u8]) -> bool {
    message == rq1(0x10, Addr::new(1, 0, 0), 13)
}

/// What the desk shows of the recorder can be old.
#[test]
fn an_edit_goes_only_to_the_song_and_the_place_that_were_just_seen() {
    let mut b = Bench::online();
    b.run(500);
    edit(&mut b, copy()).unwrap();
    b.sent.clear();
    b.run(1000);
    assert_eq!(status(&b), EditStatus::Confirmed);
    let message = remote(0x10, &copy().message().unwrap());
    let sent = b.sent.iter().position(|(_, m)| *m == message).unwrap();
    let before: Vec<_> = b.sent[..sent].iter().map(|(_, m)| m.clone()).collect();
    let asked = |is: fn(&[u8]) -> bool| before.iter().filter(|m| is(m)).count();
    assert!(asked(is_song) >= 1 && asked(is_position) >= 2, "{before:02X?}");

    // Another song was opened on the recorder a moment ago.
    b.registers.insert(Addr::new(1, 0, 0).bytes(), b'X');
    edit(&mut b, Edit::Undo).unwrap();
    b.run(4000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::NotSent, 1));
    assert_eq!(b.engine.state().song.as_ref().map(|name| &name[..1]), Some("X"));

    // It starts to run after the first of the two positions.
    edit(&mut b, Edit::Undo).unwrap();
    b.sent.clear();
    while !b.sent.iter().any(|(_, m)| is_position(m)) {
        b.run(1);
    }
    b.speed = 2.756;
    b.run(4000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::NotSent, 1));
}

#[test]
fn a_closing_that_is_late_is_still_a_closing() {
    let mut b = Bench::online();
    b.run(500);
    b.edit_answer.clear();
    b.closes = false;
    edit(&mut b, copy()).unwrap();
    b.run(1500);
    assert!(b.edits.is_empty(), "two answers are still open");
    b.engine.receive(&remote(0x10, &[0x40]), b.now);
    b.run(30);
    assert!(b.edits.is_empty(), "one answer is still open");
    b.engine.receive(&remote(0x10, &[0x40]), b.now);
    b.closes = true;
    // It looks again at where the recorder stands, and sends then.
    b.run(200);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Sent, 1), "those were not the edit's answer");
    b.run(15_000);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Unanswered, 1));
}

#[test]
fn an_answer_that_was_given_up_is_not_taken_for_a_later_one() {
    let mut b = Bench::online();
    b.lost_packets = vec![0];
    wave(&mut b, 72, 1, 1).unwrap();
    b.run(3000);
    // Someone looks at another place meanwhile. That one does not fail for it.
    b.lost_packets.clear();
    wave(&mut b, 500, 1, 4).unwrap();
    b.run(3500);
    let shown = b.engine.state().audio.wave.clone().unwrap();
    assert_eq!((shown.start, shown.points, shown.failed), (500, vec![116, 117, 118, 119], false));

    // The recorder was only busy. It answers the old question before any later one.
    b.lost_packets = vec![0];
    wave(&mut b, 72, 1, 1).unwrap();
    b.run(3000);
    b.lost_packets.clear();
    wave(&mut b, 10, 1, 1).unwrap();
    b.sent.clear();
    let is_remote = |m: &Vec<u8>| m.len() > 9 && m[5] == 0x12 && m[6] == 5;
    while !b.sent.iter().any(|(_, m)| is_remote(m)) {
        b.run(1);
    }
    let first = b.sent.iter().find(|(_, m)| is_remote(m)).unwrap().1.clone();
    for data in [&[0x43, 0, 0, 0, 0, 72][..], &[0x40]] {
        b.engine.receive(&remote(0x10, data), b.now);
    }
    assert!(is_position(&first), "what comes before the answer to a position is old: {first:02X?}");
    assert!(b.engine.state().audio.wave.as_ref().unwrap().points.is_empty());
    b.run(1000);
    let shown = b.engine.state().audio.wave.clone().unwrap();
    assert_eq!((shown.start, shown.points, shown.failed), (10, vec![10], false));
}

#[test]
fn a_coarse_waveform_is_read_in_parts_too() {
    let mut b = Bench::online();
    wave(&mut b, 0, 8192, 2).unwrap();
    b.run(3000);
    let shown = b.engine.state().audio.wave.clone().unwrap();
    // The recorder model answers with the number of the part.
    assert_eq!((shown.points, shown.failed), (vec![3, 7], false));
    let lengths = b.sent.iter().filter(|(_, m)| m.len() > 20 && m[6] == 5 && m[9] == 0x0A);
    let lengths: Vec<_> =
        lengths.map(|(_, m)| m[16..20].iter().fold(0, |n, b| n * 128 + u32::from(*b))).collect();
    assert_eq!(lengths, [2048; 8]);
}

#[test]
fn a_name_that_is_read_again_is_not_shown_as_the_answer() {
    let mut b = Bench::online();
    b.delay = Duration::from_millis(40);
    let t = take("t3v2");
    for read in [AudioRead::Name { take: t }, AudioRead::Events { take: t }] {
        b.engine.command(Command::Audio(read), b.now).unwrap();
        b.run(400);
        let known = |b: &Bench| {
            let audio = &b.engine.state().audio;
            audio.names.contains_key(&t) as u8 + audio.events.contains_key(&t) as u8
        };
        let before = known(&b);
        b.engine.command(Command::Audio(read), b.now).unwrap();
        assert_eq!(known(&b), before - 1);
        b.run(400);
        assert_eq!(known(&b), before);
    }
}

/// A page that was not on view meanwhile has to see that its picture is old.
#[test]
fn every_recording_is_counted() {
    let mut b = Bench::online();
    wave(&mut b, 0, 1, 4).unwrap();
    b.run(500);
    assert_eq!(b.engine.state().audio.recordings, 0);
    for count in 1..=2 {
        b.arm(1);
        b.engine.command(Command::Record { tracks: 1 }, b.now).unwrap();
        b.speed = 2.756;
        b.run(1000);
        let audio = &b.engine.state().audio;
        assert_eq!((audio.recordings, audio.wave.is_some()), (count, false));
        b.engine.command(Command::Transport { action: Mmc::Stop, confirmed: true }, b.now).unwrap();
        b.speed = 0.0;
        b.run(2000);
        assert_eq!(b.engine.state().audio.recordings, count);
    }
    // Another song has other audio, and the count goes on.
    b.registers.insert(Addr::new(1, 0, 0).bytes(), b'X');
    b.run(8000);
    assert_eq!(b.engine.state().song.as_ref().map(|name| &name[..1]), Some("X"));
    assert_eq!(b.engine.state().audio.recordings, 2);
}

#[test]
fn a_title_read_from_before_an_edit_does_not_let_it_through() {
    let mut b = Bench::online();
    b.closes = true;
    b.delay = Duration::from_millis(100);
    let read = rq1(common::DEVICE, Addr::new(1, 0, 0), 13);
    b.sent.clear();
    while b.sent.last().is_none_or(|(_, m)| *m != read) {
        b.run(1);
    }
    // Its answer is on the way and names the old song. Then another one is opened.
    for (i, c) in b"Master      ".iter().enumerate() {
        b.registers.insert([1, 0, i as u8], *c);
    }
    edit(&mut b, copy()).unwrap();
    b.run(4000);
    assert_eq!(b.edits, Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), EditStatus::NotSent);
    assert_eq!(b.engine.state().song.as_deref(), Some("Master"));
}

/// A recorder that was seen to close its answers, with an edit that has its
/// song and both positions and waits for the last closing only.
fn waiting_for_a_closing(b: &mut Bench) {
    b.closes = true;
    b.run(500);
    b.closes = false;
    b.sent.clear();
    edit(b, copy()).unwrap();
    let place = remote(common::DEVICE, &[4]);
    while b.sent.iter().filter(|(_, m)| *m == place).count() < 2 {
        b.run(1);
    }
    b.run(5);
    assert_eq!((status(b), b.edits.len()), (EditStatus::Waiting, 0));
}

fn closing(b: &mut Bench) {
    b.engine.receive(&remote(common::DEVICE, &[0x40]), b.now);
}

#[test]
fn a_closing_that_comes_late_does_not_send_an_edit_on_what_was_seen_long_before() {
    let mut b = Bench::online();
    waiting_for_a_closing(&mut b);
    // The recorder runs, and says so only in its position.
    b.speed = 2.756;
    b.run(1700);
    assert_eq!(b.edits.len(), 0);
    // Both answers are closed now, and nothing else is in the way.
    closing(&mut b);
    closing(&mut b);
    b.closes = true;
    b.run(1500);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::NotSent, 0));

    // One that comes soon, with the recorder at rest, sends it.
    let mut b = Bench::online();
    waiting_for_a_closing(&mut b);
    b.edit_answer.clear();
    b.run(100);
    closing(&mut b);
    closing(&mut b);
    b.run(40);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Sent, 1));
}

#[test]
fn every_answer_has_its_own_closing_and_none_of_them_confirms_an_edit() {
    let mut b = Bench::online();
    b.edit_answer.clear();
    waiting_for_a_closing(&mut b);
    b.run(100);
    // Both positions were left open. The first closing is not the last.
    closing(&mut b);
    b.run(40);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Waiting, 0));
    closing(&mut b);
    b.run(40);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Sent, 1));
    b.run(16_000);
    assert_eq!(status(&b), EditStatus::Unanswered);
}

#[test]
fn a_closing_in_the_moment_an_edit_leaves_is_not_its_answer() {
    let mut b = Bench::online();
    b.edit_answer.clear();
    edit(&mut b, copy()).unwrap();
    while b.edits.is_empty() {
        b.run(1);
    }
    // No recorder has read the message by now, let alone carried it out.
    closing(&mut b);
    assert_eq!(status(&b), EditStatus::Sent);
    b.run(20);
    closing(&mut b);
    assert_eq!(status(&b), EditStatus::Confirmed);
}

#[test]
fn an_error_for_the_waveform_before_does_not_fail_the_one_on_view() {
    let mut b = Bench::online();
    b.closes = true;
    b.run(500);
    b.lost_packets = vec![0];
    wave(&mut b, 72, 1, 1).unwrap();
    while !b.sent.iter().any(|(_, m)| m.len() > 20 && m[6] == 5 && m[9] == 0x0A) {
        b.run(1);
    }
    b.run(25);
    b.lost_packets.clear();
    let read = AudioRead::Wave { take: take("t2v1"), start: 10, step: 1, points: 1 };
    b.engine.command(Command::Audio(read), b.now).unwrap();
    b.engine.receive(&remote(common::DEVICE, &[0x41, 1]), b.now);
    b.run(800);
    let state = b.engine.state();
    let wave = state.audio.wave.as_ref().unwrap();
    assert_eq!((wave.take, wave.failed, &wave.points[..]), (take("t2v1"), false, &[10][..]));
}

#[test]
fn a_closing_that_never_comes_holds_edits_only_for_a_while() {
    let mut b = Bench::online();
    waiting_for_a_closing(&mut b);
    b.closes = true;
    b.run(3100);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::NotSent, 0));
    // By now the two closings are given up.
    edit(&mut b, copy()).unwrap();
    b.run(500);
    assert_eq!((status(&b), b.edits.len()), (EditStatus::Confirmed, 1));
}
