//! Uses the real window through clicks, drags and keys, and checks what it
//! sends to the recorder.
use egui::{Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, vec2};
use egui_kittest::{Harness, kittest::Queryable};
use std::sync::{Arc, Mutex};
use vs_engine::{Command, Link, Motion, Record, Refusal, State, Value};
use vs_link::{Desk, SendError};
use vs_proto::{Mmc, Param, Position, SendPart, Strip, TrackStatus};
use vs_studio::{console::Console, theme};

const T3: Strip = Strip::Track(2);

/// A recorder that takes every value and remembers the commands.
#[derive(Clone)]
struct Fake(Arc<Mutex<Inner>>);

/// The state, the commands so far, and why to refuse the next ones.
type Inner = (State, Vec<Command>, Option<Refusal>);

impl Desk for Fake {
    fn state(&self) -> Arc<State> {
        Arc::new(self.0.lock().unwrap().0.clone())
    }
    fn send(&self, command: Command) -> Result<u64, SendError> {
        let (state, sent, refuse) = &mut *self.0.lock().unwrap();
        if let Some(refusal) = refuse {
            return Err((*refusal).into());
        }
        if let Command::Set { strip, param: Param::Level, value } = command {
            state.strips[strip.index()][Param::Level] = Value::Sent(value);
        }
        if command == Command::ReadTracks {
            return Ok(0); // The window repeats this, so tests look at it apart.
        }
        sent.push(command);
        Ok(0)
    }
}

impl Fake {
    fn online() -> Self {
        let mut state = State { link: Link::Online, device: 16, motion: Motion::Stopped, ..State::default() };
        state.song = Some("Tape 7".into());
        state.notice = "VS-1680 connected, Device ID 17.".into();
        state.meters_on = Value::Reported(0);
        state.position = Some(Position { blocks: 2_756 * 75, sample_rate: 44_100 });
        for (i, strip) in state.strips.iter_mut().enumerate() {
            let name = Strip::from_index(i).unwrap();
            for param in Param::ALL.into_iter().filter(|p| name.address(*p).is_some()) {
                strip[param] = Value::Reported(match param {
                    Param::Level => 60,
                    Param::Pan | Param::Send(_, SendPart::Pan) => 64,
                    Param::Status => 1,
                    _ => 0,
                });
            }
        }
        Self(Arc::new(Mutex::new((state, Vec::new(), None))))
    }
    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.0.lock().unwrap().0);
    }
    fn take(&self) -> Vec<Command> {
        std::mem::take(&mut self.0.lock().unwrap().1)
    }
}

fn window(fake: &Fake, width: f32, scale: f32) -> Harness<'static, Console> {
    let desk = fake.clone();
    let mut harness = Harness::builder()
        .with_size(vec2(width, 900.0))
        .with_pixels_per_point(scale)
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(400)
        .with_context_setup(theme::install)
        .build_ui_state(move |ui, console: &mut Console| console.ui(ui, &desk), Console::default());
    harness.run();
    harness
}

fn level(strip: Strip, value: u8) -> Command {
    Command::Set { strip, param: Param::Level, value }
}

fn transport(action: Mmc) -> Command {
    Command::Transport { action, confirmed: false }
}

/// Where the cap of a fader is.
fn cap(harness: &Harness<'_, Console>, name: &str, value: u8) -> Pos2 {
    let rect = harness.get_by_label(name).rect();
    let travel = rect.height() - 34.0;
    egui::pos2(rect.left() + 15.0, rect.bottom() - 17.0 - travel * f32::from(value) / 127.0)
}

fn drag(harness: &mut Harness<'_, Console>, from: Pos2, by: f32, modifiers: Modifiers) {
    let press =
        |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    harness.event_modifiers(Event::PointerMoved(from), modifiers);
    harness.event_modifiers(press(true, from), modifiers);
    harness.step();
    for i in 1..=20 {
        let pos = from + vec2(0.0, by * i as f32 / 20.0);
        harness.event_modifiers(Event::PointerMoved(pos), modifiers);
        harness.step();
    }
    harness.event_modifiers(press(false, from + vec2(0.0, by)), modifiers);
    harness.step();
}

fn last_level(commands: &[Command]) -> u8 {
    match commands.last() {
        Some(Command::Set { param: Param::Level, value, .. }) => *value,
        other => panic!("{other:?}"),
    }
}

#[test]
fn dragging_a_fader_sends_its_way_to_the_released_value() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let travel = w.get_by_label("Track 3 level").rect().height() - 34.0;
    let start = cap(&w, "Track 3 level", 60);
    drag(&mut w, start, -travel * 30.0 / 127.0, Modifiers::NONE);
    let sent = fake.take();
    assert!(sent.len() > 5, "it moves along: {sent:?}");
    assert!(sent.iter().all(|c| matches!(c, Command::Set { strip: T3, param: Param::Level, .. })));
    assert!((89..=91).contains(&last_level(&sent)), "{sent:?}");
    // Pressing beside the cap must not make the level jump.
    let start = cap(&w, "Track 3 level", 10);
    drag(&mut w, start, 0.0, Modifiers::NONE);
    assert_eq!(fake.take(), []);
}

#[test]
fn shift_makes_a_drag_four_times_finer_and_limits_hold() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let travel = w.get_by_label("Input 2 level").rect().height() - 34.0;
    let start = cap(&w, "Input 2 level", 60);
    drag(&mut w, start, -travel * 40.0 / 127.0, Modifiers::SHIFT);
    assert!((69..=71).contains(&last_level(&fake.take())));
    let start = cap(&w, "Input 2 level", 70);
    drag(&mut w, start, 2000.0, Modifiers::NONE);
    assert_eq!(last_level(&fake.take()), 0);
}

#[test]
fn double_click_wheel_and_keys_change_a_fader() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let at = cap(&w, "Track 3 level", 60);
    for _ in 0..2 {
        for pressed in [true, false] {
            w.event(Event::PointerMoved(at));
            w.event(Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            w.step();
        }
    }
    assert_eq!(fake.take(), [level(T3, 100)]);
    let wheel = |y| Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, y),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    };
    w.event(wheel(1.0));
    w.run();
    assert_eq!(fake.take(), [level(T3, 101)], "one notch is one step");
    w.event(wheel(-2.0));
    w.run();
    assert_eq!(fake.take(), [level(T3, 99)]);
    w.key_press(Key::ArrowUp);
    w.run();
    assert_eq!(fake.take(), [level(T3, 100)]);
    w.key_press(Key::P);
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Play)], "a selected fader leaves the transport keys free");
}

#[test]
fn a_screen_reader_can_set_a_fader() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.get_by_label("Track 3 level").set_value_accesskit(77.0);
    w.run();
    assert_eq!(fake.take(), [level(T3, 77)]);
    w.get_by_label("Track 3 pan").increment_accesskit();
    w.run();
    assert_eq!(fake.take(), [Command::Set { strip: T3, param: Param::Pan, value: 65 }]);
}

#[test]
fn track_buttons_follow_the_atari() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let track = |status| Command::Track { track: 2, status };
    let mut click = |name: &str| {
        w.get_by_label(name).click();
        w.run();
        fake.take()
    };
    assert_eq!(click("Arm Track 3"), [track(TrackStatus::Arm)]);
    fake.change(|s| s.strips[2][Param::Status] = Value::Reported(0x22));
    assert_eq!(click("Arm Track 3"), [track(TrackStatus::Play)]);
    assert_eq!(click("Mute Track 3"), [track(TrackStatus::Mute)]);
    fake.change(|s| {
        s.strips[2][Param::Status] = Value::Reported(0x41);
        s.strips[2][Param::Mute] = Value::Reported(1);
    });
    let unmute = Command::Set { strip: T3, param: Param::Mute, value: 0 };
    assert_eq!(click("Mute Track 3"), [unmute, track(TrackStatus::Play)]);
    let solo = Command::Set { strip: Strip::Input(9), param: Param::Solo, value: 1 };
    assert_eq!(click("Solo Input 10"), [solo]);
    assert!(w.query_by_label("Arm Input 1").is_none());
    w.get_by_label("Track 3 status: MUTED").click();
    w.run();
    w.get_by_label("Pass the source").click();
    w.run();
    assert_eq!(fake.take(), [track(TrackStatus::Source)]);
}

#[test]
fn recording_needs_an_armed_track_and_a_yes() {
    let fake = Fake::online();
    fake.change(|s| s.tracks_checked = true);
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::R);
    w.run();
    assert!(w.query_by_label("No track is armed").is_some());
    assert!(w.query_by_label("Start recording").is_none());
    w.get_by_label("Close").click();
    w.run();

    fake.change(|s| {
        s.tracks_checked = false;
        s.strips[2][Param::Status] = Value::Reported(2);
        s.strips[4][Param::Status] = Value::Reported(2);
    });
    w.get_by_label("Record").click();
    w.run();
    assert!(w.query_by_label("Checking the tracks").is_some());
    assert!(w.query_by_label("Start recording").is_none(), "not before the recorder answered");
    fake.change(|s| s.tracks_checked = true);
    w.run();
    assert!(w.query_by_label("Record on tracks 3 and 5?").is_some());
    w.key_press(Key::P);
    w.run();
    w.key_press(Key::Escape);
    w.run();
    assert!(w.query_by_label("Start recording").is_none(), "Esc closes the question");
    assert_eq!(fake.take(), []);

    w.key_press(Key::R);
    w.run();
    w.get_by_label("Start recording").click();
    w.run();
    assert_eq!(fake.take(), [Command::Record { tracks: 0b10100 }]);
    assert!(w.query_by_label("Start recording").is_none());
}

#[test]
fn transport_keys_and_buttons_match_the_atari() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    for (key, name, action) in [
        (Key::Z, "Return to zero", Mmc::LocateZero),
        (Key::W, "Rewind", Mmc::Rewind),
        (Key::F, "Fast forward", Mmc::Forward),
        (Key::S, "Stop", Mmc::Stop),
        (Key::P, "Play", Mmc::Play),
        (Key::O, "Punch out", Mmc::PunchOut),
    ] {
        w.key_press(key);
        w.run();
        assert_eq!(fake.take(), [transport(action)], "{name} by key");
        w.get_by_label(name).click();
        w.run();
        assert_eq!(fake.take(), [transport(action)], "{name} by mouse");
    }
    for (motion, action) in [(Motion::Stopped, Mmc::Play), (Motion::Playing, Mmc::Stop)] {
        fake.change(|s| s.motion = motion);
        w.key_press(Key::Space);
        w.run();
        assert_eq!(fake.take(), [transport(action)]);
    }
    w.key_press_modifiers(Modifiers::CTRL, Key::S);
    w.run();
    assert_eq!(fake.take(), [], "Ctrl+S is not Stop");
}

#[test]
fn a_held_key_acts_once_and_an_open_menu_keeps_the_keys() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    fake.change(|s| (s.motion, s.record) = (Motion::Playing, Record::Sent));
    let space = |pressed| Event::Key {
        key: Key::Space,
        physical_key: None,
        pressed,
        repeat: false, // egui works this out itself.
        modifiers: Modifiers::NONE,
    };
    for _ in 0..6 {
        w.event(space(true));
        w.step();
        fake.change(|s| s.motion = Motion::Stopped);
    }
    assert_eq!(fake.take(), [transport(Mmc::Stop)]);
    w.event(space(false));
    fake.change(|s| s.record = Record::Off);
    w.run();
    w.get_by_label("Track 3 status: PLAY").click();
    w.run();
    w.key_press(Key::P);
    w.run();
    assert_eq!(fake.take(), []);
}

#[test]
fn scrolling_the_desk_leaves_the_levels_alone() {
    let fake = Fake::online();
    let mut w = window(&fake, 1000.0, 1.0);
    w.event(Event::PointerMoved(cap(&w, "Track 3 level", 60)));
    w.run();
    let wheel = |x, y, modifiers| Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(x, y),
        phase: TouchPhase::Move,
        source: MouseWheelSource::Unknown,
        modifiers,
    };
    for event in [
        wheel(0.0, -3.0, Modifiers::SHIFT),
        wheel(0.0, 3.0, Modifiers::CTRL),
        wheel(0.0, 3.0, Modifiers::COMMAND),
        wheel(4.0, 1.0, Modifiers::NONE),
    ] {
        w.event(event);
        w.run();
    }
    assert_eq!(fake.take(), []);
}

#[test]
fn a_fader_held_through_a_reconnection_is_let_go() {
    let changes: [fn(&mut State); 3] =
        [|s| s.epoch += 1, |s| s.link = Link::Silent, |s| s.strips[2][Param::Level] = Value::Unknown];
    for change in changes {
        let fake = Fake::online();
        let mut w = window(&fake, 1600.0, 1.0);
        let at = cap(&w, "Track 3 level", 60);
        let press = |pressed| Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let to = |w: &mut Harness<'_, Console>, y| {
            w.event(Event::PointerMoved(at + vec2(0.0, y)));
            w.step();
            fake.take()
        };
        w.event(press(true));
        to(&mut w, 0.0);
        to(&mut w, -50.0);
        assert!(!to(&mut w, -60.0).is_empty());
        fake.change(change);
        to(&mut w, -61.0);
        fake.change(|s| {
            s.link = Link::Online;
            s.strips[2][Param::Level] = Value::Reported(5);
        });
        for y in [-62.0, -70.0, -90.0] {
            assert_eq!(to(&mut w, y), []);
        }
        // It works again after a new press.
        w.event(press(false));
        w.step();
        w.event(Event::PointerMoved(cap(&w, "Track 3 level", 5)));
        w.step();
        assert_eq!(fake.take(), []);
        let start = cap(&w, "Track 3 level", 5);
        drag(&mut w, start, -100.0, Modifiers::NONE);
        assert!((10..40).contains(&last_level(&fake.take())));
    }
}

#[test]
fn what_is_only_sent_looks_and_reads_different() {
    let picture = |change: fn(&mut State)| {
        let fake = Fake::online();
        fake.change(change);
        let mut w = window(&fake, 1600.0, 1.0);
        w.render().unwrap()
    };
    let pairs: [[fn(&mut State); 2]; 4] = [
        [
            |s| s.strips[2][Param::Status] = Value::Sent(2),
            |s| s.strips[2][Param::Status] = Value::Reported(2),
        ],
        [|s| s.strips[2][Param::Solo] = Value::Sent(1), |s| s.strips[2][Param::Solo] = Value::Reported(1)],
        [|s| s.strips[18][Param::Mute] = Value::Sent(1), |s| s.strips[18][Param::Mute] = Value::Reported(1)],
        [|s| s.meters_on = Value::Sent(1), |s| s.meters_on = Value::Reported(1)],
    ];
    for [sent, reported] in pairs {
        assert_ne!(picture(sent), picture(reported));
    }
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    for (record, motion, reported, text) in [
        (Record::Off, Motion::Playing, true, "Playing"),
        (Record::Off, Motion::Playing, false, "Play sent"),
        (Record::Sent, Motion::Playing, true, "Record sent"),
        (Record::Pressed, Motion::Playing, true, "Recording"),
        (Record::OutSent, Motion::Playing, true, "Punch out sent"),
    ] {
        fake.change(|s| (s.record, s.motion, s.motion_reported) = (record, motion, reported));
        w.run();
        assert!(w.query_by_label(text).is_some(), "{text}");
    }
}

#[test]
fn unknown_values_cannot_be_changed() {
    let fake = Fake::online();
    fake.change(|s| s.strips[2] = Default::default());
    let mut w = window(&fake, 1600.0, 1.0);
    let start = cap(&w, "Track 3 level", 60);
    drag(&mut w, start, -80.0, Modifiers::NONE);
    for name in ["Arm Track 3", "Mute Track 3", "Solo Track 3", "Track 3 status: --"] {
        w.get_by_label(name).click();
        w.run();
    }
    assert_eq!(fake.take(), []);
}

#[test]
fn without_a_recorder_nothing_is_sent_and_the_reason_is_shown() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    fake.change(|s| {
        s.link = Link::Silent;
        s.notice = "Check the cables.".into();
    });
    w.run();
    assert!(w.query_by_label("The VS-1680 is not answering").is_some());
    for key in [Key::P, Key::R, Key::Space] {
        w.key_press(key);
        w.run();
    }
    let start = cap(&w, "Track 3 level", 60);
    drag(&mut w, start, -80.0, Modifiers::NONE);
    for name in ["Play", "Stop"] {
        w.get_by_label(name).click();
        w.run();
    }
    assert_eq!(fake.take(), []);
    // Once the recorder is known, Stop is worth a try even without an answer.
    fake.change(|s| s.device_known = true);
    for key in [Key::P, Key::R, Key::S] {
        w.key_press(key);
        w.run();
    }
    w.get_by_label("Stop").click();
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Stop), transport(Mmc::Stop)]);
    w.get_by_label("Try again").click();
    w.run();
    assert_eq!(fake.take(), [Command::Identify]);
}

#[test]
fn a_refused_command_says_why() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    fake.0.lock().unwrap().2 = Some(Refusal::ValueUnknown);
    w.key_press(Key::P);
    w.run_steps(3);
    assert!(w.query_by_label_contains("has not reported this value").is_some());
}

/// Pictures for review, not for comparison: `VS_SHOTS=folder cargo test shots`.
#[test]
fn shots() {
    let Some(folder) = std::env::var_os("VS_SHOTS").map(std::path::PathBuf::from) else {
        return;
    };
    let busy = Fake::online();
    busy.change(|s| {
        s.motion = Motion::Playing;
        s.motion_reported = true;
        s.tracks_checked = true;
        s.meters_on = Value::Reported(1);
        for (i, strip) in s.strips.iter_mut().enumerate() {
            strip[Param::Level] = Value::Reported([100, 79, 71, 76, 74, 127, 0][i % 7]);
            strip[Param::Pan] = Value::Reported([1, 127, 64, 40, 90][i % 5]);
            strip.meter = Some([54, 48, 41, 36, 30, 22, 0, 12][i % 8]);
        }
        s.strips[2][Param::Status] = Value::Reported(2);
        s.strips[3][Param::Status] = Value::Reported(0x41);
        s.strips[4][Param::Status] = Value::Reported(0x40);
        s.strips[5][Param::Solo] = Value::Reported(1);
        s.strips[6][Param::Level] = Value::Sent(88);
        s.strips[6][Param::Solo] = Value::Sent(1);
        s.strips[7][Param::Status] = Value::Sent(2);
        s.strips[8][Param::FaderGroup] = Value::Reported(1);
        s.strips[18][Param::Mute] = Value::Reported(1);
    });
    let unknown = Fake::online();
    unknown.change(|s| s.strips = Default::default());
    let silent = Fake::online();
    silent.change(|s| {
        s.link = Link::Silent;
        s.notice = "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, \
                    check Device ID, and check both MIDI cables."
            .into();
    });
    for (name, fake, width, scale, key) in [
        ("busy-1x", &busy, 1600.0, 1.0, None),
        ("busy-2x", &busy, 1600.0, 2.0, None),
        ("narrow", &busy, 1000.0, 1.0, None),
        ("wide", &busy, 2560.0, 1.0, None),
        ("record", &busy, 1600.0, 1.0, Some(Key::R)),
        ("unknown", &unknown, 1600.0, 1.0, None),
        ("silent", &silent, 1600.0, 1.0, None),
    ] {
        let mut w = window(fake, width, scale);
        if let Some(key) = key {
            w.key_press(key);
            w.run_steps(4);
        }
        w.render().unwrap().save(folder.join(format!("{name}.png"))).unwrap();
    }
}
