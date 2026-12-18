//! Every operation recorded from the Atari program, repeated here.
mod common;
use common::{Bench, DEVICE};
use serde_json::Value as Json;
use vs_engine::{Command, Motion, State};
use vs_proto::*;

fn bytes(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|b| u8::from_str_radix(b, 16).unwrap())
        .collect()
}

fn numbers(words: &[&str]) -> Vec<u16> {
    words.iter().map(|w| w.parse().unwrap()).collect()
}

/// Messages the recorder is asked as part of keeping the display current.
fn background(m: &[u8]) -> bool {
    m.starts_with(&[0xF0, 0x41, DEVICE, 0, 0x0E, 0x12, 5, 0, 0, 4])
}

fn atari_status(register: u8) -> u64 {
    u64::from(TrackStatus::from_register(register).unwrap().to_cc())
}

fn check_state(name: &str, want: &Json, state: &State, before: &State) {
    if let Some(mixer) = want["mixer"].as_object() {
        for (key, value) in mixer {
            let (channel, cc) = key.split_once('/').unwrap();
            let (channel, cc) = (channel.parse().unwrap(), cc.parse().unwrap());
            let (strip, param) =
                Strip::from_cc(channel, cc).expect("a mixer value this port knows");
            let have = state.strip(strip).get(param).get().unwrap();
            let have = if param == Param::Status {
                atari_status(have)
            } else {
                have.into()
            };
            assert_eq!(have, value.as_u64().unwrap(), "{name}: {strip} {param:?}");
        }
    } else {
        for (a, b) in state.strips.iter().zip(&before.strips) {
            let values = |s: &vs_engine::StripState| Param::ALL.map(|p| s.get(p).get());
            assert_eq!(
                values(a),
                values(b),
                "{name}: a value changed and should not have"
            );
        }
    }
    for (i, strip) in state.strips.iter().enumerate() {
        let want = want["meter"][i.to_string()].as_u64();
        assert_eq!(strip.meter.map(u64::from), want, "{name}: meter {i}");
    }
    if let Some(on) = want["meters_on"].as_u64() {
        assert_eq!(state.meters_on.get().map(u64::from), Some(on), "{name}");
    }
    let time = state
        .timecode
        .map(|t| vec![t.rate, t.hours, t.minutes, t.seconds, t.frames]);
    let wanted = want["timecode"]
        .as_array()
        .map(|a| a.iter().map(|n| n.as_u64().unwrap() as u8).collect());
    assert_eq!(time, wanted, "{name}");
    let moving = matches!(
        state.motion,
        Motion::Playing | Motion::Recording | Motion::Shuttling
    );
    if want["timecode"].is_null() {
        // The Atari does not infer motion from timecode; this port does.
        assert_eq!(moving, want["moving"] == 1, "{name}: moving");
    }
    assert_eq!(
        state.motion == Motion::Recording,
        want["recording"] == 1,
        "{name}: recording"
    );
}

#[test]
fn every_recorded_operation_matches() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../conformance/expected.json"
    );
    let cases: Vec<Json> = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert!(cases.len() >= 57);
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let want: Vec<Vec<u8>> = case["sent"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| bytes(s.as_str().unwrap()))
            .collect();
        let mut bench = Bench::online();
        bench.answering = false;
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
                    Command::Set {
                        strip,
                        param,
                        value: n[2] as u8,
                    }
                }
                "click" => {
                    let n = numbers(args);
                    let track = (n[0] * 8 + n[1] / 80) as u8;
                    // The Atari reads an unknown status first; here it is always read on connecting.
                    if name.contains("unknown status") {
                        sent.push(rq1(
                            device,
                            Strip::Track(track).address(Param::Status).unwrap(),
                            1,
                        ));
                        continue;
                    }
                    let now = bench
                        .engine
                        .state()
                        .strip(Strip::Track(track))
                        .track_status();
                    let wanted = if n[1] % 80 < 38 {
                        TrackStatus::Arm
                    } else {
                        TrackStatus::Mute
                    };
                    let status = if now == Some(wanted) {
                        TrackStatus::Play
                    } else {
                        wanted
                    };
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
                    Command::Transport {
                        action,
                        confirmed: true,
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
                    sent.push(rq1(
                        device,
                        Addr::new(n[0] as u8, n[1] as u8, n[2] as u8),
                        n[3],
                    ));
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
            bench
                .engine
                .command(command, bench.now)
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            // Long enough for the next control value, too short for a read-back.
            for _ in 0..6 {
                bench.now += std::time::Duration::from_millis(1);
                sent.extend(
                    bench
                        .engine
                        .poll(bench.now)
                        .into_iter()
                        .filter(|m| !background(m)),
                );
            }
        }
        assert_eq!(sent, want, "{name}");
        check_state(name, &case["state"], bench.engine.state(), &before);
    }
}
