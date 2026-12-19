//! The engine against the model in `proofs/`, about which the rules are proved.
//!
//! `proofgate` runs this: it names the Lean to ask in `LEAN`. Without it there
//! is nothing to compare with, so the test is ignored in an ordinary run.
//!
//! Not covered: what a message does once the recorder has it, and commands
//! with other values than those in `every_command`.
mod common;
use common::{Bench, DEVICE};
use std::{
    env,
    io::Write,
    process::{Command as Process, Stdio},
    time::Duration,
};
use vs_engine::{COLUMN, Command, Song, SongCommand, takes_over};
use vs_proto::*;

const RECORD: [u8; 6] = [0xF0, 0x7F, DEVICE, 6, 6, 0xF7];

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// What the model prints.
fn ask(main: &str) -> Vec<String> {
    let lean = env::var("LEAN").expect("proofgate runs this test");
    let mut model = Process::new(lean)
        .args(["--run", "/dev/stdin"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("Lean starts");
    let program = format!("import Spec.Control\nimport Spec.Record\n\n{main}");
    model.stdin.take().unwrap().write_all(program.as_bytes()).unwrap();
    let said = model.wait_with_output().unwrap();
    let text = String::from_utf8(said.stdout).unwrap();
    assert!(said.status.success(), "the model does not run: {text}");
    text.lines().map(str::to_owned).collect()
}

fn lean(since: Option<u64>) -> String {
    since.map_or("none".into(), |n| format!("(some {n})"))
}

/// Prints what differs, or how much was compared.
fn verdict(differs: &[String], compared: usize) {
    println!();
    differs.iter().take(5).for_each(|d| println!("differs: {d}"));
    println!("compared {compared}");
    assert!(differs.is_empty());
}

#[test]
#[ignore = "proofgate runs it"]
fn a_control_takes_over_like_its_model() {
    // Every position and every value for a control that is free, and for one
    // that still has its hold the moments around its end.
    let rows = |since: Option<u64>, step: usize| {
        let values = move || (0..128_u8).step_by(step);
        values().flat_map(move |before| values().map(move |now| (since, before, now)))
    };
    let cases: Vec<_> = rows(None, 1)
        .chain([0, 1, 499, 500, 501, 60_000].into_iter().flat_map(|t| rows(Some(t), 9)))
        .collect();
    let line = |(since, step): (Option<u64>, u8)| {
        format!(
            "  for b in List.range {count} do\n    for n in List.range {count} do\n      IO.println (String.ofList \
             ((List.range 128).map fun t => if takesOver {} (b * {step}) (n * {step}) t then '1' else '0'))\n",
            lean(since),
            count = 128_usize.div_ceil(step.into()),
        )
    };
    let groups = [
        (None, 1),
        (Some(0), 9),
        (Some(1), 9),
        (Some(499), 9),
        (Some(500), 9),
        (Some(501), 9),
        (Some(60_000), 9),
    ];
    let said = ask(&format!("def main : IO Unit := do\n{}", groups.map(line).concat()));
    assert_eq!(said.len(), cases.len());
    let mut differs = Vec::new();
    for ((since, before, now), row) in cases.iter().zip(&said) {
        for (there, says) in (0..128).zip(row.bytes()) {
            let takes = takes_over(since.map(ms), *before, *now, there);
            if takes != (says == b'1') {
                differs.push(format!(
                    "{since:?} from {before} to {now}, value {there}: the engine says {takes}"
                ));
            }
        }
    }
    // And the engine asks that function: each control of the mixer, for all 16
    // tracks, on a recorder that has the value, moved twice with more than the
    // hold in between. A pan of 0 does not exist.
    let at = [1, 50, 64, 100, 126, 127_u8];
    let steps: Vec<_> = at.iter().flat_map(|b| at.map(|n| (*b, n))).collect();
    let mut moves = 0;
    for (row, param) in COLUMN.into_iter().enumerate() {
        for (there, some) in at.iter().flat_map(|there| steps.chunks(16).map(move |some| (*there, some))) {
            for (track, after) in controls(row, param, there, some).into_iter().enumerate() {
                let (before, now) = some[track];
                let says = &said[usize::from(before) * 128 + usize::from(now)];
                let expected = if says.as_bytes()[usize::from(there)] == b'1' { now } else { there };
                if after != expected {
                    differs.push(format!(
                        "{param:?} of track {track} from {before} to {now}, value {there}: the recorder gets \
                         {after}"
                    ));
                }
                moves += 1;
            }
        }
    }
    verdict(&differs, cases.len() * 128 + moves);
}

/// The values that the recorder has at the end, on tracks that had the value
/// `there`, after each one's control went to the first place and, when it was
/// free again, to the second.
fn controls(row: usize, param: Param, there: u8, moves: &[(u8, u8)]) -> Vec<u8> {
    let value = |track: usize| Strip::Track(track as u8).address(param).unwrap().bytes();
    let first = [16, 20, 24, 28, 46, 50, 54, 58];
    let mut b = Bench::online();
    (0..16).for_each(|track| _ = b.registers.insert(value(track), there));
    b.engine.command(Command::ReadMixer, b.now).unwrap();
    b.run(2000);
    for (bank, moves) in moves.chunks(8).enumerate() {
        // Opened anew, so that where a control was for the other bank is forgotten.
        b.engine.surface_open(false);
        b.engine.surface_open(true);
        b.engine.surface_moved(&[0x90, [25, 26][bank], 127], b.now);
        for step in [|step: &(u8, u8)| step.0, |step: &(u8, u8)| step.1] {
            for (column, step_of) in moves.iter().enumerate() {
                b.engine.surface_moved(&[0xB0, first[column] + row as u8, step(step_of)], b.now);
            }
            b.run(1000);
        }
    }
    (0..moves.len()).map(|track| b.registers[&value(track)]).collect()
}

/// One of each command, with every yes that it can carry.
fn every_command() -> Vec<Command> {
    let take = |track| VTrack::new(track, 0).unwrap();
    let span = Span { start: 10, end: 20 };
    let (unit, confirmed) = (Unit::Fx1, true);
    let mut all = vec![
        Command::Identify,
        Command::ReadMixer,
        Command::Set { strip: Strip::Track(0), param: Param::Level, value: 90 },
        Command::Set { strip: Strip::Track(0), param: Param::Status, value: 2 },
        Command::Track { track: 3, status: TrackStatus::Arm },
        Command::ReadTracks,
        Command::Meters { on: true },
        Command::RestoreRoutes { routes: Routes::default() },
        Command::Effect { unit, algorithm: 0, field: 0, value: 1 },
        Command::SetUnit { unit, param: UnitParam::Return, value: 50 },
        Command::Algorithm { unit, number: 1, confirmed },
        Command::Patch { unit, number: 1, confirmed },
        Command::Audio(AudioRead::Name { take: take(0) }),
        Command::Audio(AudioRead::Events { take: take(0) }),
        Command::Keyboard { port: None },
        Command::Surface { port: None },
        Command::Synth { channel: 0, port: None },
        Command::Edit { edit: Edit::Erase { take: take(0), span }, confirmed },
        Command::ReadSetup,
        Command::ReadSong,
        Command::Sync { generator: SyncGen::Mtc, confirmed },
        Command::RenameSong { from: "Scratch".into(), title: "Other".into(), confirmed },
        Command::RecallMix { mix: Mix { levels: [100; 16], pans: [64; 16] }, confirmed },
        Command::Song(SongCommand::New { confirmed }),
        Command::Song(SongCommand::Open { name: None, song: Song::default(), moves: true, confirmed }),
        Command::Song(SongCommand::Capture { on: true }),
    ];
    let transport = [
        Mmc::Stop,
        Mmc::Play,
        Mmc::Forward,
        Mmc::Rewind,
        Mmc::Record,
        Mmc::PunchOut,
        Mmc::LocateZero,
        Mmc::Recall(0),
        Mmc::Store(0),
    ];
    all.extend(transport.map(|action| Command::Transport { action, confirmed }));
    // A new command does not compile here until somebody thought of it above.
    for command in &all {
        match command {
            Command::Identify | Command::ReadMixer | Command::Set { .. } | Command::Track { .. } => {}
            Command::ReadTracks
            | Command::Record { .. }
            | Command::Transport { .. }
            | Command::Meters { .. } => {}
            Command::RestoreRoutes { .. } | Command::Effect { .. } | Command::SetUnit { .. } => {}
            Command::Algorithm { .. } | Command::Patch { .. } | Command::Audio(_) | Command::Song(_) => {}
            Command::Keyboard { .. }
            | Command::Surface { .. }
            | Command::Synth { .. }
            | Command::Edit { .. } => {}
            Command::ReadSetup | Command::ReadSong | Command::Sync { .. } => {}
            Command::RenameSong { .. } | Command::RecallMix { .. } => {}
        }
    }
    all
}

fn records(b: &Bench) -> bool {
    b.sent.iter().any(|(_, m)| m[..] == RECORD)
}

#[derive(Clone, Copy, PartialEq)]
enum Besides {
    Nothing,
    /// A track's status is on its way to the recorder.
    Changing,
    Editing,
    Offline,
}

/// Whether recording is sent: on tracks `armed`, agreed to `asked`, this long after they were read.
fn engine_records(armed: u16, asked: u16, age: u64, besides: Besides) -> bool {
    let mut b = Bench::online();
    b.arm(armed);
    let status = |m: &[u8]| m[0] == 0xF0 && m[5..9] == [0x11, 2, 0, 0];
    let read = b.sent.iter().rev().find(|(_, m)| status(m)).expect("the tracks were read").0;
    match besides {
        Besides::Nothing => {}
        Besides::Changing => {
            let play = Command::Track { track: 15, status: TrackStatus::Play };
            _ = b.engine.command(play, b.now).unwrap();
        }
        Besides::Editing => {
            let take = VTrack::new(0, 0).unwrap();
            let edit = Edit::Erase { take, span: Span { start: 10, end: 20 } };
            _ = b.engine.command(Command::Audio(AudioRead::Name { take }), b.now);
            _ = b.engine.command(Command::Edit { edit, confirmed: true }, b.now).unwrap();
        }
        Besides::Offline => b.engine.lost("The port is gone."),
    }
    b.sent.clear();
    let taken = b.engine.command(Command::Record { tracks: asked }, read + ms(age)).is_ok();
    let sent = b.engine.poll(read + ms(age) + ms(5)).iter().any(|m| m[..] == RECORD);
    assert_eq!(taken, sent, "an accepted record command is sent, and no other");
    sent
}

#[test]
#[ignore = "proofgate runs it"]
fn recording_is_sent_like_its_model() {
    let masks = [0, 1, 0b101, 0x7FFF, 0x8000, 0xFFFF];
    let mut cases = Vec::new();
    for armed in masks {
        cases.extend(masks.map(|asked| (armed, asked, 100, Besides::Nothing)));
        cases.extend([2999, 3000, 3001].map(|age| (armed, armed, age, Besides::Nothing)));
        cases.extend([Besides::Changing, Besides::Editing, Besides::Offline].map(|b| (armed, armed, 100, b)));
    }
    let line = |(armed, asked, age, besides): &(u16, u16, u64, Besides)| {
        let age = if *besides == Besides::Changing { None } else { Some(*age) };
        format!(
            "  IO.println (records {{ online := {}, age := {}, editing := {}, armed := {armed} }} {asked})\n",
            *besides != Besides::Offline,
            lean(age),
            *besides == Besides::Editing,
        )
    };
    let said = ask(&format!("def main : IO Unit := do\n{}", cases.iter().map(line).collect::<String>()));
    let mut differs = Vec::new();
    for ((armed, asked, age, besides), says) in cases.iter().zip(&said) {
        let sent = engine_records(*armed, *asked, *age, *besides);
        if sent != (says == "true") {
            differs.push(format!("armed {armed:#b}, asked {asked:#b}, {age} ms: the engine sends {sent}"));
        }
    }
    // Nothing but the command to record sends it, whatever is confirmed.
    let others = every_command();
    for command in &others {
        let mut b = Bench::online();
        b.arm(0b101);
        b.sent.clear();
        _ = b.engine.command(command.clone(), b.now);
        b.run(1000);
        if records(&b) {
            differs.push(format!("{command:?} records"));
        }
    }
    assert_eq!(said.len(), cases.len());
    verdict(&differs, cases.len() + others.len());
}
