//! The recorder's MIDI settings, its song's title and count, and the mix file.
mod common;
use common::{Bench, DEVICE};
use vs_engine::{Command, Link, Refusal, SongCommand, Task, TaskKind, TaskStatus, Value};
use vs_proto::*;

const SYNC: Addr = Addr::new(0, 0, 0x20);

fn send(b: &mut Bench, command: Command) -> Result<u64, Refusal> {
    b.engine.command(command, b.now)
}

/// Data messages written to the recorder since the bench was started.
fn writes(b: &Bench) -> Vec<Vec<u8>> {
    b.sent
        .iter()
        .map(|(_, m)| m.clone())
        .filter(|m| m.len() > 6 && m[1] == 0x41 && m[5] == 0x12 && m[6] != 5)
        .collect()
}

fn status(b: &Bench) -> TaskStatus {
    b.engine.state().task.as_ref().unwrap().status
}

fn title(b: &mut Bench, text: &str) {
    for (i, c) in format!("{text:<12}").bytes().enumerate() {
        b.registers.insert([1, 0, i as u8], c);
    }
}

fn rename(b: &mut Bench, from: &str, to: &str) -> Result<u64, Refusal> {
    send(b, Command::RenameSong { from: from.into(), title: to.into(), confirmed: true })
}

fn sync(b: &mut Bench, generator: SyncGen) -> Result<u64, Refusal> {
    send(b, Command::Sync { generator, confirmed: true })
}

fn read_setup(b: &mut Bench) {
    send(b, Command::ReadSetup).unwrap();
    b.run(300);
}

fn mix() -> Mix {
    Mix { levels: std::array::from_fn(|i| 20 + 6 * i as u8), pans: std::array::from_fn(|i| 1 + 8 * i as u8) }
}

fn recall(b: &mut Bench, mix: Mix) -> Result<u64, Refusal> {
    send(b, Command::RecallMix { mix, confirmed: true })
}

#[test]
fn the_midi_settings_are_read_when_asked_for() {
    let mut b = Bench::online();
    assert_eq!(b.engine.state().setup, [Value::Unknown; 7]);
    send(&mut b, Command::ReadSetup).unwrap();
    b.run(300);
    let reads: Vec<Vec<u8>> = Setup::READS.iter().map(|(at, n)| rq1(DEVICE, *at, *n)).collect();
    let sent: Vec<Vec<u8>> = b.sent.iter().map(|(_, m)| m.clone()).filter(|m| reads.contains(m)).collect();
    assert_eq!(sent, reads);
    let state = b.engine.state();
    assert_eq!(state.setup.map(Value::get), [16, 0, 1, 1, 1, 2, 2].map(Some));
    assert_eq!(state.setup(Setup::Sync), Value::Reported(2));
    assert_eq!(state.notice, "The recorder reported its MIDI settings.");

    // Another read shows nothing old while it runs, and one value out of range stays unknown.
    b.registers.insert([0, 0, 0x1D], 3);
    b.registers.insert([0, 0, 0x16], 0);
    send(&mut b, Command::ReadSetup).unwrap();
    assert_eq!(b.engine.state().setup, [Value::Unknown; 7]);
    b.run(300);
    let state = b.engine.state();
    assert_eq!(state.setup(Setup::MixerControl), Value::Unknown);
    assert_eq!(state.notice, "The recorder reported a MIDI setting that this program does not know.");
    assert_eq!(state.setup(Setup::SysexTx), Value::Reported(0));
    assert_eq!(state.setup(Setup::Mmc), Value::Reported(2));
}

#[test]
fn settings_that_do_not_arrive_are_said_to_be_missing() {
    let mut b = Bench::online();
    b.registers.remove(&[0, 6, 0x4A]);
    send(&mut b, Command::ReadSetup).unwrap();
    b.run(4000);
    let state = b.engine.state();
    assert_eq!(state.setup(Setup::Mmc), Value::Unknown);
    assert_eq!(state.setup(Setup::DeviceId), Value::Reported(16));
    assert_eq!(state.notice, "The recorder did not report all of its MIDI settings. Read them again.");
    assert_eq!(state.link, Link::Online);
}

#[test]
fn the_sync_generator_changes_only_at_rest_after_a_read_and_a_yes() {
    let mut b = Bench::online();
    assert_eq!(sync(&mut b, SyncGen::Mtc), Err(Refusal::SetupUnread));
    read_setup(&mut b);
    let unconfirmed = Command::Sync { generator: SyncGen::Mtc, confirmed: false };
    assert_eq!(send(&mut b, unconfirmed), Err(Refusal::NeedsConfirmation));
    send(&mut b, Command::Song(SongCommand::Play)).unwrap();
    assert_eq!(sync(&mut b, SyncGen::Mtc), Err(Refusal::SongPlays));
    send(&mut b, Command::Song(SongCommand::Stop)).unwrap();
    b.speed = 2.756;
    b.run(1500);
    assert_eq!(sync(&mut b, SyncGen::Mtc), Err(Refusal::NotStopped));
    b.run(300);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(b.engine.state().task, None);
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Reported(2));
}

#[test]
fn the_sync_generator_is_written_once_and_read_back() {
    for generator in [SyncGen::Mtc, SyncGen::Clock] {
        let mut b = Bench::online();
        read_setup(&mut b);
        let number = sync(&mut b, generator).unwrap();
        assert_eq!(status(&b), TaskStatus::Running);
        assert_eq!(sync(&mut b, generator), Err(Refusal::Busy));
        b.run(1000);
        assert_eq!(writes(&b), [dt1(DEVICE, SYNC, &[generator as u8])]);
        let state = b.engine.state();
        let task = Task { number, kind: TaskKind::Sync(generator), status: TaskStatus::Confirmed };
        assert_eq!(state.task, Some(task));
        assert_eq!(state.setup(Setup::Sync), Value::Reported(generator as u8));
        assert_eq!(state.notice, "The recorder confirmed the sync generator.");
        // The next one may follow.
        sync(&mut b, SyncGen::Clock).unwrap();
    }
}

#[test]
fn a_generator_the_recorder_did_not_take_is_reported() {
    let mut b = Bench::online();
    read_setup(&mut b);
    b.deaf_to = vec![SYNC];
    sync(&mut b, SyncGen::Mtc).unwrap();
    b.run(2);
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Sent(1));
    b.run(1000);
    assert_eq!(status(&b), TaskStatus::Different);
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Reported(2));
    assert_eq!(b.engine.state().notice, "The recorder returned a different sync generator.");
}

#[test]
fn an_answer_from_before_the_change_does_not_show_as_the_generator() {
    let mut b = Bench::online();
    read_setup(&mut b);
    b.delay = std::time::Duration::from_millis(8);
    // A write just before keeps the change waiting, so that a read gets ahead of it.
    send(&mut b, Command::Meters { on: true }).unwrap();
    b.run(1);
    sync(&mut b, SyncGen::Mtc).unwrap();
    send(&mut b, Command::ReadSetup).unwrap();
    b.run(60);
    let at = |wanted: Vec<u8>| b.sent.iter().position(|(_, m)| *m == wanted).unwrap();
    assert!(at(rq1(DEVICE, SYNC, 1)) < at(dt1(DEVICE, SYNC, &[1])));
    // The answer to that read says 2, which was true when it was asked.
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Sent(1));
    assert_eq!(status(&b), TaskStatus::Running);
    b.run(1000);
    assert_eq!(status(&b), TaskStatus::Confirmed);
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Reported(1));
}

#[test]
fn a_change_without_an_answer_may_have_been_made_or_not() {
    let mut b = Bench::online();
    read_setup(&mut b);
    sync(&mut b, SyncGen::Mtc).unwrap();
    b.run(5);
    b.answering = false;
    b.run(8000);
    assert_eq!(writes(&b).len(), 1);
    assert_eq!(status(&b), TaskStatus::Unanswered);
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Unknown);
}

#[test]
fn the_number_of_songs_is_read_with_the_title() {
    let mut b = Bench::online();
    assert_eq!(b.engine.state().songs, None);
    send(&mut b, Command::ReadSong).unwrap();
    b.run(300);
    assert_eq!(b.engine.state().songs, Some(4));
    assert_eq!(b.engine.state().song.as_deref(), Some("Tobias01"));
    for (bytes, count) in [([0, 5], Some(5)), ([1, 72], Some(200)), ([1, 73], None), ([0, 0], None)] {
        b.registers.insert([1, 0, 0x22], bytes[0]);
        b.registers.insert([1, 0, 0x23], bytes[1]);
        send(&mut b, Command::ReadSong).unwrap();
        assert_eq!(b.engine.state().songs, None);
        b.run(300);
        assert_eq!(b.engine.state().songs, count, "{bytes:?}");
    }
}

#[test]
fn a_song_is_renamed_and_the_title_read_back() {
    // Whenever it is asked for, between the reads that run all the time.
    for wait in (0..800).step_by(37) {
        let mut b = Bench::online();
        b.run(wait);
        let epoch = b.engine.state().epoch;
        let number = rename(&mut b, "Tobias01", "Scratch 2").unwrap();
        assert_eq!(status(&b), TaskStatus::Running);
        assert_eq!(rename(&mut b, "Tobias01", "Third"), Err(Refusal::Busy));
        b.run(1500);
        assert_eq!(writes(&b), [dt1(DEVICE, SONG_TITLE, b"Scratch 2   ")], "{wait}");
        let state = b.engine.state();
        let task = Task { number, kind: TaskKind::Rename("Scratch 2".into()), status: TaskStatus::Confirmed };
        assert_eq!(state.task, Some(task), "{wait}");
        assert_eq!(state.song.as_deref(), Some("Scratch 2"));
        assert_eq!(state.notice, "The recorder confirmed the new title.");
        // It is the same song: nothing that was read of it is thrown away.
        assert_eq!(state.epoch, epoch, "{wait}");
        assert_eq!(state.strip(Strip::Track(3))[Param::Level], Value::Reported(100));
        b.run(3000);
        assert_eq!(b.engine.state().epoch, epoch);
        assert_eq!(b.engine.state().song.as_deref(), Some("Scratch 2"));
    }
}

#[test]
fn only_the_title_that_was_shown_is_replaced() {
    let mut b = Bench::online();
    assert_eq!(rename(&mut b, "Tobias02", "Scratch"), Err(Refusal::OtherSong));
    // Another song is opened on the recorder just before the command.
    title(&mut b, "Master");
    let epoch = b.engine.state().epoch;
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    b.run(1500);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), TaskStatus::NotSent);
    assert_eq!(b.engine.state().song.as_deref(), Some("Master"));
    assert_eq!(b.engine.state().epoch, epoch + 1);
}

#[test]
fn a_rename_waits_for_rest_and_a_yes_and_a_title_the_recorder_can_hold() {
    let mut b = Bench::online();
    for bad in ["", "  ", "Thirteen char", "T\u{e4}st", "a\nb"] {
        assert_eq!(rename(&mut b, "Tobias01", bad), Err(Refusal::OutOfRange), "{bad:?}");
    }
    let unconfirmed =
        Command::RenameSong { from: "Tobias01".into(), title: "Scratch".into(), confirmed: false };
    assert_eq!(send(&mut b, unconfirmed), Err(Refusal::NeedsConfirmation));
    send(&mut b, Command::Song(SongCommand::Play)).unwrap();
    assert_eq!(rename(&mut b, "Tobias01", "Scratch"), Err(Refusal::SongPlays));
    send(&mut b, Command::Song(SongCommand::Stop)).unwrap();
    b.speed = 2.756;
    b.run(1500);
    assert_eq!(rename(&mut b, "Tobias01", "Scratch"), Err(Refusal::NotStopped));
    b.run(300);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(b.engine.state().task, None);
}

#[test]
fn a_recorder_started_before_the_title_is_written_keeps_it() {
    let mut b = Bench::online();
    b.delay = std::time::Duration::from_millis(100);
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    b.run(20);
    b.engine.receive(&[0xFA], b.now);
    b.run(1500);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), TaskStatus::NotSent);
    assert_eq!(b.engine.state().notice, "The recorder was started. Nothing was renamed.");
}

#[test]
fn a_title_the_recorder_did_not_take_is_reported() {
    let mut b = Bench::online();
    b.deaf_to = vec![SONG_TITLE];
    let epoch = b.engine.state().epoch;
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    b.run(1500);
    assert_eq!(writes(&b).len(), 1);
    assert_eq!(status(&b), TaskStatus::Different);
    let state = b.engine.state();
    assert_eq!(state.song.as_deref(), Some("Tobias01"));
    assert_eq!(state.notice, "The recorder returned a different title.");
    assert_eq!(state.epoch, epoch);
}

#[test]
fn a_rename_without_an_answer_may_have_been_made_or_not() {
    let mut b = Bench::online();
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    while writes(&b).is_empty() {
        b.run(1);
    }
    b.answering = false;
    b.run(8000);
    assert_eq!(writes(&b).len(), 1);
    assert_eq!(status(&b), TaskStatus::Unanswered);
    // And before it was written: nothing happened.
    let mut b = Bench::online();
    b.answering = false;
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    b.run(8000);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), TaskStatus::NotSent);
}

#[test]
fn a_mix_is_recalled_with_the_two_messages_of_its_file_and_read_back() {
    let mut b = Bench::online();
    // A fader on its way is replaced by the mix.
    send(&mut b, Command::Set { strip: Strip::Track(2), param: Param::Level, value: 9 }).unwrap();
    let number = recall(&mut b, mix()).unwrap();
    assert_eq!(status(&b), TaskStatus::Running);
    assert_eq!(recall(&mut b, mix()), Err(Refusal::Busy));
    b.run(1500);
    assert_eq!(writes(&b), mix().messages(DEVICE));
    assert_eq!(b.messages().iter().filter(|m| m[0] & 0xF0 == 0xB0).count(), 0);
    let state = b.engine.state();
    assert_eq!(state.task, Some(Task { number, kind: TaskKind::Mix, status: TaskStatus::Confirmed }));
    assert_eq!(state.notice, "The recorder confirmed the mix.");
    for track in 0..16 {
        let strip = state.strip(Strip::Track(track));
        assert_eq!(strip[Param::Level], Value::Reported(mix().levels[usize::from(track)]));
        assert_eq!(strip[Param::Pan], Value::Reported(mix().pans[usize::from(track)]));
    }
    // The inputs are not part of it.
    assert_eq!(state.strip(Strip::Input(0))[Param::Level], Value::Reported(100));
    let gap = b.sent.iter().filter(|(_, m)| writes(&b).contains(m)).map(|(at, _)| *at).collect::<Vec<_>>();
    assert!(gap[1] - gap[0] >= std::time::Duration::from_millis(30), "{gap:?}");
}

#[test]
fn a_mix_the_recorder_took_only_in_part_is_reported() {
    for deaf in [Mix::LEVELS, Mix::PANS] {
        let mut b = Bench::online();
        b.deaf_to = vec![deaf];
        recall(&mut b, mix()).unwrap();
        b.run(1500);
        assert_eq!(writes(&b).len(), 2);
        assert_eq!(status(&b), TaskStatus::Different);
        assert_eq!(b.engine.state().notice, "The recorder has other levels or pans than the mix.");
    }
}

#[test]
fn a_mix_is_not_recalled_without_a_yes_or_while_recording_or_with_bad_values() {
    let mut b = Bench::online();
    assert_eq!(
        send(&mut b, Command::RecallMix { mix: mix(), confirmed: false }),
        Err(Refusal::NeedsConfirmation)
    );
    let silent = Mix { pans: [0; 16], ..mix() };
    assert_eq!(recall(&mut b, silent), Err(Refusal::OutOfRange));
    let loud = Mix { levels: [128; 16], ..mix() };
    assert_eq!(recall(&mut b, loud), Err(Refusal::OutOfRange));
    b.arm(1);
    send(&mut b, Command::Record { tracks: 1 }).unwrap();
    b.speed = 2.756;
    b.run(1500);
    assert_eq!(recall(&mut b, mix()), Err(Refusal::Recording));
    b.run(300);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(b.engine.state().task, None);
}

#[test]
fn a_mix_without_an_answer_may_have_been_set_or_not() {
    let mut b = Bench::online();
    recall(&mut b, mix()).unwrap();
    while writes(&b).len() < 2 {
        b.run(1);
    }
    b.answering = false;
    b.run(8000);
    assert_eq!(writes(&b).len(), 2);
    assert_eq!(status(&b), TaskStatus::Unanswered);
}

#[test]
fn a_recorder_that_goes_away_ends_what_was_under_way() {
    let mut b = Bench::online();
    read_setup(&mut b);
    sync(&mut b, SyncGen::Mtc).unwrap();
    b.run(5);
    b.engine.lost("The MIDI port is gone.");
    assert_eq!(status(&b), TaskStatus::Unanswered);
    assert_eq!(b.engine.state().setup, [Value::Unknown; 7]);
    assert_eq!(b.engine.state().songs, None);
}

#[test]
fn a_recorder_started_just_before_a_change_keeps_what_it_has() {
    let mut b = Bench::online();
    read_setup(&mut b);
    sync(&mut b, SyncGen::Mtc).unwrap();
    b.engine.receive(&[0xFA], b.now);
    b.run(1000);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), TaskStatus::NotSent);
    assert_eq!(b.engine.state().notice, "The recorder was started. Its sync generator is as it was.");
    assert_eq!(b.engine.state().setup(Setup::Sync), Value::Reported(2));

    // Recording that begins before the mix is sent, and between its two messages.
    for sent in [0, 1] {
        let mut b = Bench::online();
        b.arm(1);
        recall(&mut b, mix()).unwrap();
        while writes(&b).len() < sent {
            b.run(1);
        }
        send(&mut b, Command::Record { tracks: 1 }).unwrap();
        b.run(1000);
        assert_eq!(writes(&b).len(), sent);
        assert_eq!(status(&b), [TaskStatus::NotSent, TaskStatus::Different][sent]);
    }
}

#[test]
fn one_change_is_made_at_a_time() {
    let edit = Edit::Erase { take: "t1v1".parse().unwrap(), span: Span { start: 0, end: 1000 } };
    let edit = Command::Edit { edit, confirmed: true };
    let restore = Command::RestoreRoutes { routes: Routes::default() };
    let mut b = Bench::online();
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    assert_eq!(send(&mut b, edit.clone()), Err(Refusal::Busy));
    assert_eq!(send(&mut b, restore.clone()), Err(Refusal::Busy));
    b.run(1500);
    assert_eq!(status(&b), TaskStatus::Confirmed);

    send(&mut b, restore).unwrap();
    assert_eq!(rename(&mut b, "Scratch", "Third"), Err(Refusal::Restoring));
    assert_eq!(recall(&mut b, mix()), Err(Refusal::Restoring));
    b.run(8000);
    assert_eq!(b.engine.state().restoring, None);

    send(&mut b, edit).unwrap();
    assert_eq!(rename(&mut b, "Scratch", "Third"), Err(Refusal::Editing));
    assert_eq!(recall(&mut b, mix()), Err(Refusal::Editing));
    assert_eq!(b.engine.state().task.as_ref().unwrap().kind, TaskKind::Rename("Scratch".into()));
}

#[test]
fn an_answer_from_before_the_mix_never_shows_as_a_level() {
    // Quick and slow answers to a read of the levels or pans that left just before the mix.
    for (delay, row) in [(60, Mix::LEVELS), (60, Mix::PANS), (400, Mix::LEVELS), (400, Mix::PANS)] {
        let mut b = Bench::online();
        b.delay = std::time::Duration::from_millis(delay);
        let read = rq1(DEVICE, row, STRIPS as u16);
        b.sent.clear();
        while b.sent.last().is_none_or(|(_, m)| *m != read) {
            b.run(1);
        }
        let asked = b.now;
        b.sent.clear();
        recall(&mut b, mix()).unwrap();
        while writes(&b).len() < 2 {
            b.run(1);
        }
        assert!(b.now < asked + b.delay, "the answer is still on its way");
        for _ in 0..3000 {
            b.run(1);
            let state = b.engine.state();
            for track in 0..16 {
                let strip = state.strip(Strip::Track(track));
                let (i, at) = (usize::from(track), b.now);
                assert_eq!(strip[Param::Level].get(), Some(mix().levels[i]), "{delay} {at:?} {track}");
                assert_eq!(strip[Param::Pan].get(), Some(mix().pans[i]), "{delay} {at:?} {track}");
            }
        }
        assert_eq!(status(&b), TaskStatus::Confirmed, "{delay} {row:?}");
    }
}

#[test]
fn a_title_read_from_before_the_command_does_not_let_a_rename_through() {
    let mut b = Bench::online();
    b.delay = std::time::Duration::from_millis(100);
    let read = rq1(DEVICE, SONG_TITLE, 13);
    b.sent.clear();
    while b.sent.last().is_none_or(|(_, m)| *m != read) {
        b.run(1);
    }
    // Its answer is on the way, and says what the title was. Then another song is opened.
    title(&mut b, "Master");
    rename(&mut b, "Tobias01", "Scratch").unwrap();
    b.run(2500);
    assert_eq!(writes(&b), Vec::<Vec<u8>>::new());
    assert_eq!(status(&b), TaskStatus::NotSent);
    assert_eq!(b.engine.state().song.as_deref(), Some("Master"));
}

#[test]
fn one_read_back_that_stays_out_ends_the_change_and_not_the_connection() {
    // The generator.
    let mut b = Bench::online();
    read_setup(&mut b);
    sync(&mut b, SyncGen::Mtc).unwrap();
    b.run(5);
    b.registers.remove(&[0, 0, 0x20]);
    b.run(4000);
    let state = b.engine.state();
    assert_eq!(status(&b), TaskStatus::Unanswered);
    assert_eq!(
        state.notice,
        "The recorder did not answer. Read its MIDI settings to see the sync generator."
    );
    assert_eq!(state.setup(Setup::Sync), Value::Unknown);
    assert_eq!(state.setup(Setup::Mmc), Value::Reported(2));
    assert_eq!(state.link, Link::Online);

    // The title, before it is written and after.
    for written in [false, true] {
        let mut b = Bench::online();
        if !written {
            b.registers.remove(&[1, 0, 5]);
        }
        rename(&mut b, "Tobias01", "Scratch").unwrap();
        while written && writes(&b).is_empty() {
            b.run(1);
        }
        b.run(2);
        b.registers.remove(&[1, 0, 5]);
        b.run(4000);
        let state = b.engine.state();
        assert_eq!(writes(&b).len(), usize::from(written));
        assert_eq!(status(&b), if written { TaskStatus::Unanswered } else { TaskStatus::NotSent });
        let notice = if written {
            "The recorder did not answer. Look at its display for the title."
        } else {
            "The recorder did not answer. Nothing was renamed."
        };
        assert_eq!(state.notice, notice);
        assert_eq!(state.link, Link::Online);
    }

    // The mix.
    let mut b = Bench::online();
    recall(&mut b, mix()).unwrap();
    while writes(&b).len() < 2 {
        b.run(1);
    }
    b.run(2);
    b.registers.remove(&[2, 6, 0x61]);
    b.run(4000);
    assert_eq!(status(&b), TaskStatus::Unanswered);
    assert_eq!(b.engine.state().notice, "The recorder did not answer. Read the mixer to see the mix.");
    assert_eq!(b.engine.state().link, Link::Online);
}

#[test]
fn a_title_the_recorder_has_not_taken_yet_decides_nothing() {
    let mut seen = 0;
    for wait in (0..800).step_by(11) {
        let mut b = Bench::online();
        b.write_delay = std::time::Duration::from_millis(250);
        b.run(wait);
        let epoch = b.engine.state().epoch;
        rename(&mut b, "Tobias01", "Scratch").unwrap();
        while writes(&b).is_empty() {
            b.run(1);
        }
        let written = b.now;
        b.run(2500);
        // A read of the title that was answered with the old one, after the write.
        let read = rq1(DEVICE, SONG_TITLE, 13);
        let early = |(at, m): &(std::time::Duration, Vec<u8>)| {
            *m == read && *at >= written && *at < written + b.write_delay
        };
        seen += u32::from(b.sent.iter().any(early));
        assert_eq!(status(&b), TaskStatus::Confirmed, "{wait}");
        assert_eq!(b.engine.state().epoch, epoch, "{wait}");
        assert_eq!(b.engine.state().song.as_deref(), Some("Scratch"));
    }
    assert!(seen > 10, "{seen}");
}
