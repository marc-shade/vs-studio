//! Every operation recorded from the Atari program, repeated here.
mod common;
use common::{Bench, DEVICE};
use serde_json::Value as Json;
use vs_engine::{Command, Motion, Record, State, TaskStatus, Value};
use vs_proto::*;

fn bytes(text: &str) -> Vec<u8> {
    text.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
}

fn numbers(words: &[&str]) -> Vec<u16> {
    words.iter().map(|w| w.parse().unwrap()).collect()
}

/// Messages the recorder is asked as part of keeping the display current.
fn background(m: &[u8]) -> bool {
    m.starts_with(&[0xF0, 0x41, DEVICE, 0, 0x0E, 0x12, 5, 0, 0, 4])
        || (m.len() == 14 && m[5] == 0x11 && (m[6] != 2 || m[11] >= 12))
}

fn atari_status(register: u8) -> u64 {
    u64::from(TrackStatus::from_register(register).unwrap().to_cc())
}

fn check_state(name: &str, want: &Json, state: &State, before: &State) {
    if let Some(mixer) = want["mixer"].as_object() {
        for (key, value) in mixer {
            let (channel, cc) = key.split_once('/').unwrap();
            let (channel, cc) = (channel.parse().unwrap(), cc.parse().unwrap());
            let (strip, param) = Strip::from_cc(channel, cc).expect("a mixer value this port knows");
            let have = state.strip(strip)[param].get().unwrap();
            let have = if param == Param::Status { atari_status(have) } else { have.into() };
            assert_eq!(have, value.as_u64().unwrap(), "{name}: {strip} {param:?}");
        }
    } else {
        for (a, b) in state.strips.iter().zip(&before.strips) {
            let values = |s: &vs_engine::StripState| Param::ALL.map(|p| s[p].get());
            assert_eq!(values(a), values(b), "{name}: a value changed and should not have");
        }
    }
    for (i, strip) in state.strips.iter().enumerate() {
        let want = want["meter"][i.to_string()].as_u64();
        assert_eq!(strip.meter.map(u64::from), want, "{name}: meter {i}");
    }
    if let Some(on) = want["meters_on"].as_u64() {
        assert_eq!(state.meters_on.get().map(u64::from), Some(on), "{name}");
    }
    let time = state.timecode.map(|t| vec![t.rate, t.hours, t.minutes, t.seconds, t.frames]);
    let wanted = want["timecode"].as_array().map(|a| a.iter().map(|n| n.as_u64().unwrap() as u8).collect());
    assert_eq!(time, wanted, "{name}");
    let moving = matches!(state.motion, Motion::Playing | Motion::Shuttling);
    if want["timecode"].is_null() {
        // The Atari does not infer motion from timecode; this port does.
        assert_eq!(moving, want["moving"] == 1, "{name}: moving");
    }
    assert_eq!(state.record == Record::Sent, want["recording"] == 1, "{name}: recording");
}

/// The Atari clicks its way to one setting; this port is given the command.
/// What has to match is the message that changes it, not the reads around it.
fn same_setting(name: &str, setting: &str, want: Vec<Vec<u8>>) {
    let words: Vec<&str> = setting.split(' ').collect();
    let (strip, param): (Strip, Param) = (words[0].parse().unwrap(), words[1].parse().unwrap());
    let value = words[2].parse().unwrap();
    let mut bench = Bench::online();
    bench.engine.command(Command::Set { strip, param, value }, bench.now).unwrap();
    bench.run(1000);
    let is_read = |m: &[u8]| m[0] == 0xF0 && m[5] == 0x11;
    let sent: Vec<_> = bench.sent.iter().map(|(_, m)| m.clone()).filter(|m| !background(m)).collect();
    let changes = |all: Vec<Vec<u8>>| all.into_iter().filter(|m| !is_read(m)).collect::<Vec<_>>();
    assert_eq!(changes(sent), changes(want), "{name}");
    assert_eq!(bench.engine.state().strip(strip)[param], vs_engine::Value::Reported(value), "{name}");
}

/// A command as the port's own JSON, against the clicks that do the same.
fn same_command(name: &str, case: &Json, want: Vec<Vec<u8>>) {
    let command: Command = serde_json::from_value(case["command"].clone()).unwrap();
    let mut bench = Bench::new();
    // What the Atari was told about the recorder is true here from the start.
    for step in case["steps"].as_array().unwrap() {
        if let Some(reply) = step.as_str().unwrap().strip_prefix("rx ") {
            let reply = bytes(reply);
            let at = Addr::new(reply[6], reply[7], reply[8]);
            for (i, value) in reply[9..reply.len() - 2].iter().enumerate() {
                bench.registers.insert(at.offset(i as u16).bytes(), *value);
            }
        }
    }
    bench.start();
    bench.engine.command(command.clone(), bench.now).unwrap_or_else(|e| panic!("{name}: {e}"));
    bench.run(1500);
    // The Atari sends a patch as one block.
    let changes = |all: Vec<Vec<u8>>| {
        let read = |m: &[u8]| m[0] == 0xF0 && m[5] == 0x11;
        all.into_iter().filter(|m| !read(m) && !background(m)).flatten().collect::<Vec<_>>()
    };
    let sent = bench.sent.iter().map(|(_, m)| m.clone()).collect();
    assert_eq!(changes(sent), changes(want), "{name}");
    let state = bench.engine.state();
    match command {
        Command::Effect { unit, field, value, .. } => {
            assert_eq!(
                state.effect(unit).values[usize::from(field)],
                vs_engine::Value::Reported(value),
                "{name}"
            );
        }
        Command::SetUnit { unit, param, value } => {
            assert_eq!(state.effect(unit)[param], vs_engine::Value::Reported(value), "{name}");
        }
        Command::Algorithm { unit, number, .. } => {
            assert_eq!(state.effect(unit).algorithm, Some(number.into()), "{name}");
        }
        Command::Patch { unit, number, .. } => {
            assert_eq!(state.effect(unit).algorithm, Some(number % 100 % 36), "{name}");
        }
        other => panic!("{name}: no check for {other:?}"),
    }
}

/// The last message of the Atari's audio page. Those before it read the names
/// of the V-Tracks it steps through.
fn same_audio(name: &str, case: &Json, want: Vec<Vec<u8>>) {
    let want = want.last().unwrap();
    let mut bench = Bench::online();
    let command = serde_json::from_value(case["command"].clone()).unwrap();
    if let Command::Audio(read @ AudioRead::Wave { .. }) = command {
        // The engine asks for long ones in pieces.
        assert_eq!(remote(DEVICE, &read.message().unwrap()), *want, "{name}");
        return;
    }
    bench.engine.command(command, bench.now).unwrap_or_else(|e| panic!("{name}: {e}"));
    bench.run(1000);
    assert_eq!(bench.sent.iter().filter(|(_, m)| m == want).count(), 1, "{name}");
}

/// MIDI settings, the song's title and the mix file, as the Atari's Session page.
fn same_session(name: &str, case: &Json, want: Vec<Vec<u8>>) {
    let command: Command = serde_json::from_value(case["command"].clone()).unwrap();
    let mut bench = Bench::online();
    if matches!(command, Command::Sync { .. }) {
        bench.engine.command(Command::ReadSetup, bench.now).unwrap();
        bench.run(300);
        bench.sent.clear();
    }
    bench.engine.command(command.clone(), bench.now).unwrap_or_else(|e| panic!("{name}: {e}"));
    bench.run(2000);
    let sent: Vec<&Vec<u8>> = bench.sent.iter().map(|(_, m)| m).collect();
    let of = |wanted: &[Vec<u8>]| -> Vec<Vec<u8>> {
        sent.iter().filter(|m| wanted.contains(m)).map(|m| (*m).clone()).collect()
    };
    let writes: Vec<Vec<u8>> =
        sent.iter().filter(|m| m[1] == 0x41 && m[5] == 0x12 && m[6] != 5).map(|m| (*m).clone()).collect();
    let done = bench.engine.state().task.as_ref().map(|task| task.status);
    match command {
        Command::ReadSetup => {
            assert_eq!(of(&want), want, "{name}");
            assert!(bench.engine.state().setup.iter().all(|v| matches!(v, Value::Reported(_))), "{name}");
        }
        Command::Sync { generator, .. } => {
            // The four reads, the change, and the generator read back.
            assert_eq!(writes, [want[4].clone()], "{name}");
            let last = sent.iter().rposition(|m| **m == want[5]).unwrap();
            assert!(last > sent.iter().position(|m| **m == want[4]).unwrap(), "{name}");
            assert_eq!(done, Some(TaskStatus::Confirmed), "{name}");
            assert_eq!(bench.engine.state().setup(Setup::Sync), Value::Reported(generator as u8), "{name}");
        }
        Command::ReadSong => {
            // The Atari reads the 12 characters, the port also the sample rate behind them.
            assert_eq!(want[0], rq1(DEVICE, SONG_TITLE, 12), "{name}");
            assert!(sent.contains(&&rq1(DEVICE, SONG_TITLE, 13)), "{name}");
            assert_eq!(of(&want[1..]), want[1..], "{name}");
            assert_eq!(bench.engine.state().songs, Some(4), "{name}");
        }
        Command::RenameSong { title, .. } => {
            assert_eq!(writes, [want[3].clone()], "{name}");
            assert_eq!(done, Some(TaskStatus::Confirmed), "{name}");
            assert_eq!(bench.engine.state().song.as_deref(), Some(title.as_str()), "{name}");
        }
        Command::RecallMix { mix, .. } => {
            let file = bytes(case["file"].as_str().unwrap());
            assert_eq!(mix.encode(DEVICE), file, "{name}");
            assert_eq!(Mix::decode(&file, DEVICE), Ok(mix), "{name}");
            // Its two reads when it saves, then the two messages of the file.
            assert_eq!(want[..2], [rq1(DEVICE, Mix::LEVELS, 16), rq1(DEVICE, Mix::PANS, 16)], "{name}");
            assert_eq!(writes, want[2..], "{name}");
            assert_eq!(done, Some(TaskStatus::Confirmed), "{name}");
        }
        other => panic!("{name}: {other:?}"),
    }
}

/// The Atari's routing file, and how it sends one back to the recorder.
fn same_routing(name: &str, case: &Json, want: Vec<Vec<u8>>) {
    let routes: Routes = serde_json::from_value(case["routes"].clone()).unwrap();
    if let Some(file) = case["file"].as_str() {
        let file = bytes(file);
        assert_eq!(routes.to_file(DEVICE), file, "{name}");
        assert_eq!(Routes::from_file(&file), Ok(routes), "{name}");
        return;
    }
    let mut bench = Bench::online();
    bench.engine.command(Command::RestoreRoutes { routes }, bench.now).unwrap();
    bench.run(6000);
    let first = Row::nth(0).unwrap().addr();
    // The Atari saved the file before it restored it, with reads only.
    let writes = want.iter().position(|m| m[5] == 0x12).unwrap();
    let routing = |m: &[u8]| {
        let at = Addr::new(m[6], m[7], m[8]);
        m[0] == 0xF0 && m[5] >= 0x11 && at.distance(first).is_some_and(|d| d < 512)
    };
    let sent: Vec<_> = bench.sent.iter().map(|(_, m)| m.clone()).filter(|m| routing(m)).collect();
    assert_eq!(sent[..64], want[writes..], "{name}");
    assert_eq!(bench.engine.state().routes(), Some(routes), "{name}");
}

/// The Atari loads `JOYMAP.CFG`, or the file kept at the last save, tells
/// what it found and saves the map it uses then.
fn same_joymap(name: &str, case: &Json) {
    let step = case["steps"][0].as_str().unwrap();
    let (op, text) = step.split_once(' ').unwrap_or((step, ""));
    // With a bar both files are there, the kept one after it, and either may be empty.
    let (text, after) = match text.split_once('|') {
        Some((text, after)) => (bytes(text), Some(bytes(after))),
        None => (bytes(text), None),
    };
    let (file, kept) = match (op, text.is_empty()) {
        ("joy_both", _) => (Some(&text[..]), after.as_deref()),
        (_, true) => (None, None),
        ("joy", _) => (Some(&text[..]), None),
        ("joy_bak", _) => (None, Some(&text[..])),
        other => panic!("{name}: {other:?}"),
    };
    let (map, found) = JoyMap::load(file, kept);
    let told = match found {
        JoyLoad::Own | JoyLoad::Preset => "",
        JoyLoad::Recovered => "Previous joystick map recovered.",
        JoyLoad::Unreadable => "Joystick map unreadable. Using Studio controls.",
    };
    assert_eq!(case["notices"][0], told, "{name}");
    assert_eq!(map.encode(), bytes(case["file"].as_str().unwrap()), "{name}");
}

#[test]
fn every_recorded_operation_matches() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../conformance/expected.json");
    let cases: Vec<Json> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 418);
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        if name.starts_with("song ") {
            continue; // In song.rs.
        }
        let want: Vec<Vec<u8>> =
            case["sent"].as_array().unwrap().iter().map(|s| bytes(s.as_str().unwrap())).collect();
        if let Some(setting) = case["set"].as_str() {
            same_setting(name, setting, want);
            continue;
        }
        if name.starts_with("audio") {
            same_audio(name, case, want);
            continue;
        }
        if name.starts_with("session ") {
            same_session(name, case, want);
            continue;
        }
        if name.starts_with("joystick ") {
            same_joymap(name, case);
            continue;
        }
        if case["command"].is_object() {
            same_command(name, case, want);
            continue;
        }
        if case["routes"].is_array() {
            same_routing(name, case, want);
            continue;
        }
        let mut bench = Bench::online();
        if case["steps"].as_array().unwrap().iter().any(|s| s == "transport 6") {
            bench.arm(1);
        }
        bench.answering = false;
        // Until the last question stays open, so that no new one gets in between.
        bench.run(300);
        let before = bench.engine.state().clone();
        let mut sent = Vec::new();
        let mut device = DEVICE;
        for step in case["steps"].as_array().unwrap() {
            let words: Vec<&str> = step.as_str().unwrap().split_whitespace().collect();
            let args = &words[1..];
            let command = match words[0] {
                "rx" => {
                    bench.engine.receive(&bytes(&args.join(" ")), bench.now);
                    continue;
                }
                "cc" => {
                    let n = numbers(args);
                    let (strip, param) = Strip::from_cc(n[0] as u8, n[1] as u8).unwrap();
                    Command::Set { strip, param, value: n[2] as u8 }
                }
                "click" => {
                    let n = numbers(args);
                    let track = (n[0] * 8 + n[1] / 80) as u8;
                    // The Atari reads an unknown status first; here it is always read on connecting.
                    if name.contains("unknown status") {
                        sent.push(rq1(device, Strip::Track(track).address(Param::Status).unwrap(), 1));
                        continue;
                    }
                    let now = bench.engine.state().strip(Strip::Track(track)).track_status();
                    let wanted = if n[1] % 80 < 38 { TrackStatus::Arm } else { TrackStatus::Mute };
                    let status = if now == Some(wanted) { TrackStatus::Play } else { wanted };
                    Command::Track { track, status }
                }
                "transport" | "zero" | "recall" | "store" => {
                    let n = numbers(args);
                    let action = match (words[0], n.first()) {
                        ("zero", _) => Mmc::LocateZero,
                        ("recall", Some(slot)) => Mmc::Recall(*slot as u8),
                        ("store", Some(slot)) => Mmc::Store(*slot as u8),
                        (_, Some(1)) => Mmc::Stop,
                        (_, Some(3)) => Mmc::Play,
                        (_, Some(4)) => Mmc::Forward,
                        (_, Some(5)) => Mmc::Rewind,
                        (_, Some(6)) => Mmc::Record,
                        (_, Some(7)) => Mmc::PunchOut,
                        other => panic!("{name}: {other:?}"),
                    };
                    if device != DEVICE {
                        sent.push(mmc(device, action));
                        continue;
                    }
                    match action {
                        Mmc::Record => Command::Record { tracks: 1 },
                        _ => Command::Transport { action, confirmed: true },
                    }
                }
                // Building blocks without a command of their own yet.
                "device" => {
                    device = numbers(args)[0] as u8;
                    continue;
                }
                "identify" => {
                    sent.push(identity_request((args[0] == "0").then_some(device)));
                    continue;
                }
                "read" => {
                    let n = numbers(args);
                    sent.push(rq1(device, Addr::new(n[0] as u8, n[1] as u8, n[2] as u8), n[3]));
                    continue;
                }
                "write" => {
                    let n = numbers(&args[..3]);
                    let addr = Addr::new(n[0] as u8, n[1] as u8, n[2] as u8);
                    sent.push(dt1(device, addr, &bytes(&args[3..].join(" "))));
                    continue;
                }
                "remote" => {
                    sent.push(remote(device, &bytes(&args.join(" "))));
                    continue;
                }
                other => panic!("{name}: unknown operation {other}"),
            };
            bench.engine.command(command, bench.now).unwrap_or_else(|e| panic!("{name}: {e}"));
            // Long enough for the next control value, too short for a read-back.
            for _ in 0..6 {
                bench.now += std::time::Duration::from_millis(1);
                sent.extend(bench.engine.poll(bench.now).into_iter().filter(|m| !background(m)));
            }
        }
        assert_eq!(sent, want, "{name}");
        check_state(name, &case["state"], bench.engine.state(), &before);
    }
}
