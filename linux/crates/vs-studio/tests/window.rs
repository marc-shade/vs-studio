//! Uses the real window through clicks, drags and keys, and checks what it
//! sends to the recorder.
use egui::{
    Event, Key, Modifiers, MouseWheelSource, MouseWheelUnit, PointerButton, Pos2, TouchPhase, pos2, vec2,
};
use egui_kittest::{
    Harness,
    kittest::{NodeT, Queryable},
};
use std::{
    fs::{self, File},
    io::Write,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use vs_engine::{
    Clock, Command, EditState, EditStatus, Engine, Link, Motion, Note, Playback, Record, Refusal, Song,
    SongCommand, State, Task, TaskKind, TaskStatus, Value, Wave,
};
use vs_link::{Desk, JoyFile, MixFiles, RouteFiles, SendError, SongFiles};
use vs_proto::{
    Algorithm, AudioRead, Edit, Identity, Input, Mix, Mmc, Param, Position, Routes, SendPart, Setup, Span,
    Strip, SyncGen, TrackStatus, Unit, UnitParam, VTrack,
};
use vs_studio::{
    console::Console,
    gamepad::{Axes, Pad},
    theme,
};

const T3: Strip = Strip::Track(2);

/// A recorder that takes every value and remembers the commands. Its song is
/// kept by the real engine.
#[derive(Clone)]
struct Fake(Arc<Mutex<Inner>>, Arc<Mutex<Engine>>);

/// The state, the commands so far, why to refuse the next ones, and the
/// number that the next ones get.
type Inner = (State, Vec<Command>, Option<Refusal>, u64);

/// Every waveform has its own, as in the engine.
fn next_number() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Loud from this block on, and silent before.
const LOUD: u32 = 20_000;

impl Desk for Fake {
    fn state(&self) -> Arc<State> {
        Arc::new(self.0.lock().unwrap().0.clone())
    }
    fn send(&self, command: Command) -> Result<u64, SendError> {
        let (state, sent, refuse, number) = &mut *self.0.lock().unwrap();
        if let Some(refusal) = refuse {
            return Err((*refusal).into());
        }
        if let Command::Set { strip, param: param @ (Param::Level | Param::Pan), value } = command {
            state.strips[strip.index()][param] = Value::Sent(value);
        }
        if let Command::RestoreRoutes { .. } = command {
            state.restoring = Some(0);
        }
        // Until a test says that the read is done.
        if command == Command::ReadMixer {
            state.reading = true;
        }
        if command == Command::ReadTracks {
            return Ok(0); // The window repeats this, so tests look at it apart.
        }
        if matches!(command, Command::Song(_) | Command::Keyboard { .. } | Command::Synth { .. }) {
            let mut engine = self.1.lock().unwrap();
            let done = engine.command(command.clone(), std::time::Duration::ZERO);
            state.session = engine.state().session.clone();
            let ports = &engine.state().ports;
            (state.ports.keyboard, state.ports.synths) = (ports.keyboard.clone(), ports.synths.clone());
            sent.push(command);
            return done.map_err(Into::into);
        }
        if let Command::Surface { port } = &command {
            state.ports.surface.clone_from(port);
        }
        if let Command::Audio(read) = command {
            let audio = &mut state.audio;
            match read {
                AudioRead::Name { take } => _ = audio.names.insert(take, format!("V.T {take}")),
                AudioRead::Events { take } => _ = audio.events.insert(take, u32::from(take.track())),
                AudioRead::Wave { take, start, step, points } => {
                    let point = |i| match start + i * u32::from(step) {
                        ..LOUD => 0,
                        block => 85 + (block / 900 * 37 % 41) as u8,
                    };
                    let points = (0..points.into()).map(point).collect::<Vec<_>>();
                    let wanted = points.len() as u16;
                    audio.wave = Some(Wave {
                        number: next_number(),
                        take,
                        start,
                        step,
                        wanted,
                        points,
                        failed: false,
                    });
                }
            }
        }
        sent.push(command);
        Ok(*number)
    }
}

impl Fake {
    fn online() -> Self {
        let mut state = State { link: Link::Online, device: 16, motion: Motion::Stopped, ..State::default() };
        state.song = Some("Tape 7".into());
        state.motion_reported = true;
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
        for unit in Unit::ALL {
            run(&mut state, unit, u16::from(matches!(unit, Unit::Fx2 | Unit::Fx4)));
            let effect = &mut state.effects[unit as usize];
            effect.return_level = Value::Reported(100);
            effect.insert = Value::Reported(0);
            (effect.insert_send, effect.insert_return) = (Value::Reported(7), Value::Reported(7));
        }
        Self(Arc::new(Mutex::new((state, Vec::new(), None, 0))), Arc::new(Mutex::new(Engine::new(16))))
    }
    /// The number of the commands from now on. It is 0 until a test says so.
    fn number(&self, number: u64) {
        self.0.lock().unwrap().3 = number;
    }
    fn change(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.0.lock().unwrap().0);
    }
    fn take(&self) -> Vec<Command> {
        std::mem::take(&mut self.0.lock().unwrap().1)
    }
}

/// Makes a unit run an algorithm, with every field in the middle.
fn run(state: &mut State, unit: Unit, number: u16) {
    let algorithm = Algorithm::get(number).unwrap();
    let effect = &mut state.effects[unit as usize];
    (effect.algorithm, effect.name) = (Some(number), algorithm.name.clone());
    effect.values = algorithm.fields.iter().map(|f| Value::Reported((f.low + f.high) / 2)).collect();
}

/// Where one test keeps its routing files.
fn folder(test: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vs-window-{}-{test}", std::process::id()))
}

fn window(fake: &Fake, width: f32, scale: f32) -> Harness<'static, Console> {
    window_in("none", fake, width, scale)
}

fn window_in(test: &str, fake: &Fake, width: f32, scale: f32) -> Harness<'static, Console> {
    window_of(test, fake, vec2(width, 900.0), scale)
}

fn window_of(test: &str, fake: &Fake, size: egui::Vec2, scale: f32) -> Harness<'static, Console> {
    let files = RouteFiles::at(folder(test));
    let songs = SongFiles::at(folder(test).join("songs"));
    let mixes = MixFiles::at(folder(test).join("mixes"));
    let pad = Pad::at(folder(test).join("pad"), Axes::default());
    let map = JoyFile::at(folder(test).join("joymap.cfg"));
    let desk = fake.clone();
    let mut harness = Harness::builder()
        .with_size(size)
        .with_pixels_per_point(scale)
        .with_step_dt(1.0 / 60.0)
        .with_max_steps(400)
        .with_context_setup(theme::install)
        .build_ui_state(
            move |ui, console: &mut Console| console.ui(ui, &desk),
            Console::with_files(files).with_songs(songs).with_mixes(mixes).with_gamepad(pad, map),
        );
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

fn set(strip: Strip, param: &str, value: u8) -> Command {
    Command::Set { strip, param: param.parse().unwrap(), value }
}

#[test]
fn the_panel_follows_the_selected_strip() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let shows =
        |w: &Harness<'_, Console>, name: &str| w.query_by_label(&format!("{name} low gain")).is_some();
    assert!(shows(&w, "Track 1"));
    w.get_by_label("Select Track 3").click();
    w.run();
    assert!(shows(&w, "Track 3") && !shows(&w, "Track 1"));
    w.key_press(Key::ArrowLeft);
    w.run();
    assert!(shows(&w, "Track 2"));
    for _ in 0..30 {
        w.key_press(Key::ArrowRight);
        w.run();
    }
    assert!(shows(&w, "Input 10"), "the last strip is the end");
    assert_eq!(fake.take(), [], "choosing a strip sends nothing");
    // Whatever is touched on the desk is selected.
    w.get_by_label("Solo Track 5").click();
    w.run();
    assert!(shows(&w, "Track 5"));
    // An arrow still chooses the strip while a fader has the keyboard.
    w.get_by_label("Track 7 level").focus();
    w.run();
    w.key_press(Key::ArrowRight);
    w.run();
    assert!(shows(&w, "Track 6"));
    w.key_press(Key::E);
    w.run();
    assert!(!shows(&w, "Track 6"));
    w.get_by_label_contains("Show EQ, sends").click();
    w.run();
    assert!(shows(&w, "Track 6"));
}

/// Where a fader of the USB mixer stands, by its column from 0 and place in it.
fn stands(fake: &Fake, column: usize, param: Param, at: u8) {
    let row = vs_engine::COLUMN.iter().position(|p| *p == param).unwrap();
    fake.change(|s| s.surface.at[column][row] = Some(at));
}

#[test]
fn the_desk_shows_where_the_mixers_controls_wait() {
    let fake = Fake::online();
    fake.change(|s| (s.surface.open, s.surface.bank) = (true, 1));
    let mut w = window(&fake, 1600.0, 1.0);
    for track in 1..=16 {
        let shown = shown(&w, &format!("Track {track} is moved by the mixer"));
        assert_eq!(shown, track > 8, "track {track}");
    }
    assert!(w.query_by_label_contains("The mixer's control").is_none(), "nothing is known of them");
    // The fader of track 11 is at 60 and its pan in the middle.
    stands(&fake, 2, Param::Level, 20);
    stands(&fake, 2, Param::Pan, 100);
    stands(&fake, 3, Param::Level, 90);
    w.run();
    let up = "The mixer's control for Track 11 level is at 20. It takes over at 60: up.";
    let mark = w.get_by_label(up).rect().center();
    let place = cap(&w, "Track 11 level", 20);
    assert!((mark.y - place.y).abs() < 1.0, "{mark} {place}");
    assert!(shown(&w, "The mixer's control for Track 11 pan is at 100. It takes over at 64: left."));
    assert!(shown(&w, "The mixer's control for Track 12 level is at 90. It takes over at 60: down."));
    // The mark does not stand in the way of the fader.
    drag(&mut w, mark, -50.0, Modifiers::NONE);
    assert!(last_level(&fake.take()) > 60);
    let level = fake.state().strips[10][Param::Level].get().unwrap();
    stands(&fake, 2, Param::Level, level);
    w.run();
    assert!(w.query_by_label_contains("Track 11 level is at").is_none(), "it has taken over");
    // Sends are in the panel of the selected strip.
    stands(&fake, 4, "fx2_level".parse().unwrap(), 50);
    w.get_by_label("Select Track 13").click();
    w.run();
    assert!(shown(&w, "The mixer's control for Track 13 FX2 send level is at 50. It takes over at 0: left."));
    fake.change(|s| s.surface.open = false);
    w.run();
    assert!(w.query_by_label_contains("The mixer's control").is_none());
    assert!(w.query_by_label_contains("is moved by the mixer").is_none());
}

#[test]
fn the_mixers_port_is_chosen_on_the_session_page() {
    let fake = Fake::online();
    let port = "MIDI Mix MIDI 1".to_owned();
    fake.change(|s| s.ports.inputs = vec!["KeyStep MIDI 1".into(), port.clone()]);
    let mut w = session_page("none", &fake);
    assert!(shown(&w, "Works tracks: --"));
    w.get_by_label("Mixer: No mixer").click();
    w.run();
    w.get_by_label(&port).click();
    w.run();
    assert_eq!(fake.take(), [Command::Surface { port: Some(port.clone()) }]);
    fake.change(|s| (s.surface.open, s.surface.bank) = (true, 1));
    w.run();
    assert!(shown(&w, "Works tracks: 9 to 16"));
    fake.change(|s| {
        s.surface.open = false;
        s.ports.inputs.truncate(1);
        s.ports.troubles = vec!["Juno-60 is not plugged in.".into(), format!("{port} is not plugged in.")];
    });
    w.run();
    assert!(shown(&w, "MIDI Mix MIDI 1 is not plugged in.") && !shown(&w, "Juno-60 is not plugged in."));
    w.get_by_label("Mixer: MIDI Mix MIDI 1, not plugged in").click();
    w.run();
    w.get_by_label("No mixer").click();
    w.run();
    assert_eq!(fake.take(), [Command::Surface { port: None }]);
}

#[test]
fn every_control_of_the_panel_sends_its_setting() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.get_by_label("Select Input 10").click();
    w.run();
    let strip = Strip::Input(9);
    let mut covered = std::collections::BTreeSet::new();
    for (label, param) in [
        ("low frequency", "low_freq"),
        ("low gain", "low_gain"),
        ("middle frequency", "mid_freq"),
        ("middle gain", "mid_gain"),
        ("middle Q", "mid_q"),
        ("high frequency", "high_freq"),
        ("high gain", "high_gain"),
        ("FX1 send level", "fx1_level"),
        ("FX1 send pan", "fx1_pan"),
        ("FX2 send level", "fx2_level"),
        ("FX2 send pan", "fx2_pan"),
        ("FX3 send level", "fx3_level"),
        ("FX3 send pan", "fx3_pan"),
        ("FX4 send level", "fx4_level"),
        ("FX4 send pan", "fx4_pan"),
        ("AUX send level", "aux_level"),
        ("AUX send pan", "aux_pan"),
        ("FX1 insert send", "insert1_send"),
        ("FX1 insert return", "insert1_return"),
        ("FX2 insert send", "insert2_send"),
        ("FX2 insert return", "insert2_return"),
        ("FX3 insert send", "insert3_send"),
        ("FX3 insert return", "insert3_return"),
        ("FX4 insert send", "insert4_send"),
        ("FX4 insert return", "insert4_return"),
    ] {
        w.get_by_label(&format!("Input 10 {label}")).focus();
        w.run();
        w.key_press(Key::ArrowUp);
        w.run();
        let old = if param.ends_with("_pan") { 64 } else { 0 };
        assert_eq!(fake.take(), [set(strip, param, old + 1)], "{label}");
        assert!(covered.insert(param));
    }
    for (label, param, value) in [
        ("phase inverted", "phase", 1),
        ("EQ", "eq_on", 1),
        ("FX1 send pre", "fx1_switch", 1),
        ("FX2 send post", "fx2_switch", 2),
        ("FX3 send pre", "fx3_switch", 1),
        ("FX4 send post", "fx4_switch", 2),
        ("AUX send off", "aux_switch", 0),
    ] {
        if value == 0 {
            fake.change(|s| s.strips[25]["aux_switch".parse().unwrap()] = Value::Reported(1));
            w.run();
        }
        w.get_by_label(&format!("Input 10 {label}")).click();
        w.run();
        assert_eq!(fake.take(), [set(strip, param, value)], "{label}");
        // Once it is lit, a switch goes back and one of three stays.
        fake.change(|s| s.strips[25][param.parse().unwrap()] = Value::Reported(value));
        w.run();
        w.get_by_label(&format!("Input 10 {label}")).click();
        w.run();
        let back = if param.contains("switch") { vec![] } else { vec![set(strip, param, 0)] };
        assert_eq!(fake.take(), back, "{label}");
        assert!(covered.insert(param));
    }
    for (label, param, option, value) in [
        ("fader group: No group", "fader_group", "8", 8),
        ("FX1 insert: Off", "insert1_mode", "InsS", 4),
        ("FX2 insert: Off", "insert2_mode", "Ins", 1),
        ("FX3 insert: Off", "insert3_mode", "InsL", 2),
        ("FX4 insert: Off", "insert4_mode", "InsR", 3),
    ] {
        w.get_by_label(&format!("Input 10 {label}")).click();
        w.run();
        w.get_by_label(option).click();
        w.run();
        assert_eq!(fake.take(), [set(strip, param, value)], "{label}");
        assert!(covered.insert(param));
    }
    // These are on the desk or on pages of their own, and the link is only read.
    let desk = ["level", "pan", "status", "mute", "solo", "take", "link"];
    let left: Vec<_> = Param::ALL
        .iter()
        .map(|p| p.name())
        .filter(|n| !covered.contains(n) && !desk.contains(n) && !n.starts_with("bus"))
        .collect();
    assert!(left.is_empty(), "no control for {left:?}");
}

#[test]
fn a_linked_pair_shows_and_sends_the_eq_and_sends_of_its_odd_strip() {
    let fake = Fake::online();
    fake.change(|s| {
        for strip in &mut s.strips[8..16] {
            strip[Param::Link] = Value::Reported(1);
        }
        s.strips[8][Param::LowGain] = Value::Reported(80);
        s.eq_mode = Value::Reported(0);
    });
    let mut w = window(&fake, 1600.0, 1.0);
    for _ in 0..9 {
        w.key_press(Key::ArrowRight);
    }
    w.run();
    assert!(w.query_by_label("Track 10 low gain").is_none());
    assert!(w.query_by_label("Track 9 middle gain").is_none(), "the EQ has two bands");
    for (name, param, value) in
        [("Track 9 low gain", "low_gain", 81), ("Track 9 FX1 send level", "fx1_level", 1)]
    {
        w.get_by_label(name).focus();
        w.run();
        w.key_press(Key::ArrowUp);
        w.run();
        assert_eq!(fake.take(), [set(Strip::Track(8), param, value)]);
    }
    w.get_by_label("Track 10 phase inverted").click();
    w.run();
    assert_eq!(fake.take(), [set(Strip::Track(9), "phase", 1)], "the rest stays its own");
}

#[test]
fn an_unknown_setting_cannot_be_changed() {
    let fake = Fake::online();
    fake.change(|s| s.strips[0] = Default::default());
    let mut w = window(&fake, 1600.0, 1.0);
    for label in ["phase inverted", "EQ", "FX1 send pre", "fader group: Group --", "FX1 insert: --"] {
        w.get_by_label(&format!("Track 1 {label}")).click();
        w.run();
    }
    for label in ["low gain", "FX1 send level", "FX1 insert send"] {
        let at = w.get_by_label(&format!("Track 1 {label}")).rect().center();
        drag(&mut w, at, -60.0, Modifiers::NONE);
    }
    assert_eq!(fake.take(), []);
}

#[test]
fn a_held_knob_stays_with_its_strip() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    let at = w.get_by_label("Track 1 low gain").rect().center();
    let press = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    w.event(Event::PointerMoved(at));
    w.event(press(true));
    w.step();
    for i in 1..=20 {
        if i == 10 {
            w.key_press(Key::ArrowRight);
        }
        w.event(Event::PointerMoved(at - vec2(0.0, 3.0 * i as f32)));
        w.step();
    }
    w.event(press(false));
    w.run();
    let sent = fake.take();
    assert!(!sent.is_empty());
    assert!(sent.iter().all(|c| matches!(c, Command::Set { strip: Strip::Track(0), .. })), "{sent:?}");
}

#[test]
fn routing_switches_change_their_strip_and_bus() {
    let fake = Fake::online();
    fake.change(|s| s.strips[25][Param::Route(15)] = Value::Reported(1));
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num2);
    w.run();
    for (label, strip, bus, value) in [
        ("Track 1 to bus 1", Strip::Track(0), 0, 1),
        ("Track 16 to bus 2", Strip::Track(15), 1, 1),
        ("Input 1 to bus 9", Strip::Input(0), 8, 1),
        ("Input 10 to bus 16", Strip::Input(9), 15, 0),
    ] {
        w.get_by_label(label).click();
        w.run();
        assert_eq!(fake.take(), [Command::Set { strip, param: Param::Route(bus), value }], "{label}");
    }
    for strip in 1..=16 {
        for bus in 1..=16 {
            w.get_by_label(&format!("Track {strip} to bus {bus}"));
        }
    }
    // Nothing to switch before the recorder has reported it.
    fake.change(|s| s.strips[0][Param::Route(0)] = Value::Unknown);
    w.run();
    w.get_by_label("Track 1 to bus 1").click();
    w.run();
    assert_eq!(fake.take(), []);
}

#[test]
fn a_saved_routing_is_restored_after_a_yes() {
    let fake = Fake::online();
    fake.change(|s| s.strips[4][Param::Route(2)] = Value::Reported(1));
    let mut saved = Routes::default();
    saved.set(2, Strip::Track(4), true);
    let mut w = window_in("restore", &fake, 1600.0, 1.0);
    w.key_press(Key::Num2);
    w.run();
    w.get_by_label("Name").focus();
    w.run();
    // Letters and digits that mean something elsewhere are text here.
    w.get_by_label("Name").type_text("Rep 1");
    for key in [Key::R, Key::P, Key::Num1, Key::Space] {
        w.key_press(key);
    }
    w.run();
    assert_eq!(fake.take(), []);
    w.get_by_label("Save").click();
    w.run();
    w.get_by_label_contains("Saved as \"Rep 1\"");
    let files = RouteFiles::at(folder("restore"));
    assert_eq!(files.load("Rep 1"), Ok(saved));

    let ask = |w: &mut Harness<'_, Console>| {
        w.get_by_label("Restore...").click();
        w.run();
        w.get_by_label("Rep 1").click();
        w.run();
    };
    fake.change(|s| s.strips[4][Param::Route(2)] = Value::Reported(0));
    w.run();
    ask(&mut w);
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    fake.change(|s| s.motion = Motion::Playing);
    ask(&mut w);
    w.get_by_label("Restore").click();
    w.run();
    assert_eq!(fake.take(), [], "not while the recorder runs");
    fake.change(|s| s.motion = Motion::Stopped);
    w.run();
    w.get_by_label("Restore").click();
    w.step();
    assert_eq!(fake.take(), [Command::RestoreRoutes { routes: saved }]);
    assert_eq!(files.load("Before restore 1"), Ok(Routes::default()));
    w.run();
    w.get_by_label_contains("Restoring: 0 of 32");
    w.get_by_label("Track 1 to bus 1").click();
    w.run();
    assert_eq!(fake.take(), [], "no switch moves meanwhile");

    // It ends well only when the recorder has every switch.
    fake.change(|s| s.restoring = None);
    w.run();
    assert_eq!(w.query_all_by_label_contains("only in part").count(), 2, "on the page and in the line");
    // A second try with half a routing leaves the one from before alone.
    fake.change(|s| s.strips[0][Param::Route(0)] = Value::Reported(1));
    ask(&mut w);
    w.get_by_label("Restore").click();
    w.step();
    assert_eq!(files.load("Before restore 1"), Ok(Routes::default()));
    assert!(files.load("Before restore 2").is_ok_and(|r| r.get(0, Strip::Track(0))));
    fake.change(|s| {
        s.strips[0][Param::Route(0)] = Value::Reported(0);
        s.restoring = None;
        s.strips[4][Param::Route(2)] = Value::Reported(1);
    });
    w.run();
    w.get_by_label_contains("confirmed all 416");
    std::fs::remove_dir_all(folder("restore")).unwrap();
}

#[test]
fn v_tracks_change_while_the_recorder_stands_still() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.get_by_label_contains("V-TRACKS page").click();
    w.run();
    w.get_by_label("Track 16 V-Track 16").click();
    w.run();
    let take = Command::Set { strip: Strip::Track(15), param: Param::Take, value: 15 };
    assert_eq!(fake.take(), [take]);
    w.get_by_label("Track 1 V-Track 1").click();
    w.run();
    assert_eq!(fake.take(), [], "it plays that one already");
    fake.change(|s| s.motion = Motion::Playing);
    w.run();
    w.get_by_label_contains("Stop the recorder to change");
    w.get_by_label("Track 1 V-Track 2").click();
    w.run();
    assert_eq!(fake.take(), []);
    // The transport works on every page.
    w.key_press(Key::S);
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Stop)]);
    w.key_press(Key::E);
    w.run();
    w.get_by_label("Track 1 level");
}

#[test]
fn every_field_of_every_effect_sends_its_value() {
    std::thread::scope(|scope| {
        for first in 0..6 {
            scope.spawn(move || every_field_sends_its_value((first..36).step_by(6)));
        }
    });
}

fn every_field_sends_its_value(algorithms: impl Iterator<Item = u16>) {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    for number in algorithms {
        fake.change(|s| run(s, Unit::Fx1, number));
        w.run();
        let algorithm = Algorithm::get(number).unwrap();
        for (i, field) in algorithm.fields.iter().enumerate() {
            let middle = (field.low + field.high) / 2;
            let name = format!("FX1 {}", field.name);
            let control = w.get_by_label(&name);
            control.scroll_to_me();
            w.run();
            let value = if field.is_switch() {
                w.get_by_label(&name).click();
                1 - middle
            } else {
                w.get_by_label(&name).focus();
                w.run();
                w.key_press(Key::ArrowUp);
                middle + 1
            };
            w.run();
            let (algorithm, field) = (number as u8, i as u8);
            assert_eq!(fake.take(), [Command::Effect { unit: Unit::Fx1, algorithm, field, value }], "{name}");
        }
    }
}

#[test]
fn settings_of_a_unit_send_to_that_unit() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.key_press(Key::ArrowRight);
    w.key_press(Key::ArrowRight);
    w.run();
    let set = |param, value| Command::SetUnit { unit: Unit::Fx3, param, value };
    w.get_by_label("FX3 master insert").click();
    w.run();
    assert_eq!(fake.take(), [set(UnitParam::Insert, 1)]);
    for (name, param, value) in [
        ("FX3 return level", UnitParam::Return, 99),
        ("FX3 master insert send", UnitParam::InsertSend, 6),
        ("FX3 master insert return", UnitParam::InsertReturn, 6),
    ] {
        w.get_by_label(name).focus();
        w.run();
        w.key_press(Key::ArrowDown);
        w.run();
        assert_eq!(fake.take(), [set(param, value)], "{name}");
    }
}

#[test]
fn another_effect_or_patch_is_loaded_after_a_yes() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    w.get_by_label("FX2: Delay").click();
    w.run();
    w.get_by_label("Delay").click();
    w.run();
    assert!(w.query_by_label("35  Mastering Tool Kit").is_none(), "runs only on the first of a pair");
    w.get_by_label("2  Stereo Delay Chorus").click();
    w.run();
    w.get_by_label_contains("Load Stereo Delay Chorus into FX2?");
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    w.get_by_label("Delay").click();
    w.run();
    w.get_by_label("2  Stereo Delay Chorus").click();
    w.run();
    w.get_by_label("Load").click();
    w.run();
    assert_eq!(fake.take(), [Command::Algorithm { unit: Unit::Fx2, number: 2, confirmed: true }]);
    w.get_by_label("Load patch...").click();
    w.run();
    w.key_press(Key::Num1);
    w.run();
    w.get_by_label("Load").click();
    w.run();
    assert_eq!(fake.take(), [Command::Patch { unit: Unit::Fx2, number: 0, confirmed: true }]);
}

#[test]
fn effects_are_not_loaded_into_a_moving_recorder_or_another_song() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    w.get_by_label("Load patch...").click();
    w.run();
    fake.change(|s| s.motion = Motion::Playing);
    w.run();
    w.get_by_label("Load").click();
    w.run();
    assert_eq!(fake.take(), []);
    fake.change(|s| (s.motion, s.epoch) = (Motion::Stopped, s.epoch + 1));
    w.run();
    assert!(w.query_by_label("Load").is_none(), "the question was about the song before");
}

/// 2 to 200 is the range of this field.
#[test]
fn a_value_outside_the_range_is_shown_and_left_alone() {
    let fake = Fake::online();
    let names = &Algorithm::all()[0].fields;
    let at = names.iter().position(|f| f.name == "EQ: Low EQ Frequency").unwrap();
    fake.change(|s| s.effects[0].values[at] = Value::Sent(0));
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    assert_eq!(fake.take(), []);
    w.get_by_label("FX1 EQ: Low EQ Frequency").focus();
    w.run();
    w.key_press(Key::ArrowUp);
    w.run();
    let set = Command::Effect { unit: Unit::Fx1, algorithm: 0, field: at as u8, value: 2 };
    assert_eq!(fake.take(), [set]);
}

#[test]
fn a_held_knob_ends_with_its_effect() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    let at = w.get_by_label("FX1 Reverb: Effect Level").rect().center();
    let modifiers = Modifiers::NONE;
    let button =
        |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    w.event(Event::PointerMoved(at));
    w.event(button(true, at));
    w.step();
    w.event(Event::PointerMoved(at - vec2(0.0, 20.0)));
    w.step();
    assert!(!fake.take().is_empty());
    fake.change(|s| run(s, Unit::Fx1, 20));
    w.step();
    w.event(Event::PointerMoved(at - vec2(0.0, 60.0)));
    w.step();
    assert_eq!(fake.take(), [], "the new effect keeps its values");
}

#[test]
fn a_unit_that_does_not_answer_says_so_and_sends_nothing() {
    let fake = Fake::online();
    fake.change(|s| s.effects[3] = vs_engine::EffectState { silent: true, ..Default::default() });
    let mut w = window(&fake, 1600.0, 1.0);
    w.key_press(Key::Num4);
    w.run();
    w.get_by_label("FX4: No answer").click();
    w.run();
    w.get_by_label_contains("FX4 does not answer.");
    w.get_by_label("Load patch...").click();
    w.get_by_label("FX4 return level").click();
    w.run();
    assert_eq!(fake.take(), []);
}

fn vt(text: &str) -> VTrack {
    text.parse().unwrap()
}

fn audio_page(fake: &Fake) -> Harness<'static, Console> {
    let mut w = window(fake, 1600.0, 1.0);
    w.key_press(Key::Num5);
    w.run();
    // It waits a moment before it reads a waveform.
    (0..20).for_each(|_| w.step());
    w
}

fn waves(commands: &[Command]) -> Vec<(VTrack, u32, u16, u16)> {
    let wave = |c: &Command| match c {
        Command::Audio(AudioRead::Wave { take, start, step, points }) => {
            Some((*take, *start, *step, *points))
        }
        _ => None,
    };
    commands.iter().filter_map(wave).collect()
}

fn drag_to(w: &mut Harness<'_, Console>, from: Pos2, to: Pos2) {
    let modifiers = Modifiers::NONE;
    let button =
        |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    w.event(Event::PointerMoved(from));
    w.step();
    w.event(button(true, from));
    w.step();
    w.event(Event::PointerMoved(from + (to - from) / 2.0));
    w.step();
    w.event(Event::PointerMoved(to));
    w.step();
    w.event(button(false, to));
    w.run();
}

fn pick(w: &mut Harness<'_, Console>, menu: &str, item: &str) {
    w.get_by_label_contains(menu).click();
    w.run();
    w.get_by_label(item).click();
    w.run();
}

#[test]
fn only_the_part_of_a_waveform_in_view_is_read_and_only_once() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    let first = waves(&fake.take());
    let [(take, 0, 128, points)] = first[..] else { panic!("{first:?}") };
    assert_eq!(take, vt("t1v1"));
    assert!((700..=800).contains(&points), "{points}");
    for _ in 0..600 {
        w.step();
    }
    assert_eq!(waves(&fake.take()), [], "it knows this");

    // Scrolled by 200 points: only the new ones.
    w.key_press(Key::ArrowRight);
    (0..20).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()), [(take, u32::from(points) * 128, 128, 200)]);
    // Coarser points follow from the finer ones, as far as those go.
    w.key_press(Key::ArrowLeft);
    w.get_by_label("Zoom out").click();
    (0..20).for_each(|_| w.step());
    let read = waves(&fake.take());
    assert!(read.iter().all(|(_, start, step, _)| *step == 256 && *start >= 100_000), "{read:?}");

    // Never while the recorder runs, and nothing old after a recording.
    fake.change(|s| s.motion = Motion::Playing);
    w.get_by_label("Zoom in").click();
    w.get_by_label("Zoom in").click();
    (0..40).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()), []);
    fake.change(|s| s.record = Record::Pressed);
    w.step();
    fake.change(|s| (s.record, s.motion, s.audio.wave) = (Record::Off, Motion::Stopped, None));
    (0..40).for_each(|_| w.step());
    let read = waves(&fake.take());
    assert_eq!((read.len(), read[0].3), (1, points), "all of it: {read:?}");
}

#[test]
fn a_waveform_that_does_not_come_is_asked_for_again_only_by_hand() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    fake.take();
    pick(&mut w, "From track", "Track 2");
    fake.change(|s| s.audio.wave = None);
    (0..20).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1);
    w.get_by_label("Read again").click();
    (0..20).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1, "what the recorder sent before may be out of date");
    fake.change(|s| {
        let wave = s.audio.wave.as_mut().unwrap();
        (wave.failed, wave.points) = (true, Vec::new());
    });
    w.step();
    fake.take();
    (0..600).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()), []);
    w.get_by_label("Read again").click();
    (0..20).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1);
}

fn names_and_counts(commands: &[Command]) -> usize {
    let read = |c: &&Command| matches!(c, Command::Audio(AudioRead::Name { .. } | AudioRead::Events { .. }));
    commands.iter().filter(read).count()
}

#[test]
fn read_again_also_asks_for_the_names_and_counts() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    assert_eq!(names_and_counts(&fake.take()), 2);
    (0..600).for_each(|_| w.step());
    assert_eq!(names_and_counts(&fake.take()), 0, "they are known");
    w.get_by_label("Read again").click();
    (0..20).for_each(|_| w.step());
    assert_eq!(names_and_counts(&fake.take()), 2, "a name can be changed on the recorder itself");
    (0..600).for_each(|_| w.step());
    assert_eq!(names_and_counts(&fake.take()), 0, "once");
}

#[test]
fn a_recording_made_while_another_page_shows_makes_the_picture_old() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    (0..300).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1);
    press(&mut w, &[Key::Num1]);
    fake.change(|s| {
        s.audio.recordings += 1;
        (s.audio.wave, s.audio.events) = Default::default();
    });
    w.run();
    fake.take();
    w.key_press(Key::Num5);
    (0..40).for_each(|_| w.step());
    let asked = fake.take();
    assert_eq!((waves(&asked).len(), names_and_counts(&asked)), (1, 2), "{asked:?}");
}

#[test]
fn a_question_about_audio_that_changed_meanwhile_is_taken_back() {
    let ask = |w: &mut Harness<'static, Console>| {
        let wave = w.get_by_label("Waveform").rect();
        let at = |x: f32| pos2(wave.left() + x, wave.center().y);
        drag_to(w, at(400.0), at(200.0));
        w.get_by_label("ERASE").click();
        w.run();
        assert!(shown(w, "Go ahead"));
    };
    let edits = |fake: &Fake| fake.take().into_iter().filter(|c| matches!(c, Command::Edit { .. })).count();
    // The span was marked on audio that was recorded over since.
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    ask(&mut w);
    fake.change(|s| {
        s.record = Record::Sent;
        s.audio.recordings += 1;
        s.audio.wave = None;
    });
    w.run();
    fake.change(|s| (s.record, s.motion, s.motion_reported) = (Record::Off, Motion::Stopped, true));
    w.run();
    assert!(!shown(&w, "Go ahead"));
    assert_eq!(edits(&fake), 0);

    // Or that another desk edited.
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    ask(&mut w);
    fake.change(|s| s.audio.moved += 1);
    w.run();
    assert!(!shown(&w, "Go ahead"));

    // One that nothing happened to is still answered.
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    ask(&mut w);
    w.run();
    w.get_by_label("Go ahead").click();
    w.run();
    assert_eq!(edits(&fake), 1);
}

#[test]
fn an_edit_made_while_another_page_shows_makes_the_picture_old() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    (0..60).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1);
    press(&mut w, &[Key::Num1]);
    // An erase, and after it a rename, which is the last edit then.
    let rename = Edit::Rename { take: vt("t1v1"), name: "New".into() };
    fake.change(|s| {
        (s.audio.wave, s.audio.moved) = (None, s.audio.moved + 1);
        s.audio.events.clear();
        s.audio.edit = Some(EditState { number: 901, edit: rename, status: EditStatus::Confirmed });
    });
    w.run();
    fake.take();
    press(&mut w, &[Key::Num5]);
    (0..60).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1);
}

/// The real recorder gives no position while it plays, so the computer counts
/// it. Such a time is shown as counted, and it is no place to cut at.
#[test]
fn a_position_that_the_computer_counts_is_told_apart_and_marks_nothing() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    let counted = "Position counted by this computer: the recorder gives none while it plays";
    assert!(shown(&w, "Position of the recorder") && !shown(&w, counted));
    assert!(!w.get_by_label("To at the recorder's position").accesskit_node().is_disabled());
    fake.change(|s| (s.motion, s.position_counted) = (Motion::Playing, true));
    w.run();
    assert!(shown(&w, counted) && !shown(&w, "Position of the recorder"));
    for mark in ["Start", "End", "To"] {
        let set = format!("{mark} at the recorder's position");
        assert!(w.get_by_label(&set).accesskit_node().is_disabled(), "{mark}");
    }
    fake.change(|s| (s.motion, s.position_counted) = (Motion::Stopped, false));
    w.run();
    assert!(shown(&w, "Position of the recorder") && !shown(&w, counted));
    assert!(!w.get_by_label("To at the recorder's position").accesskit_node().is_disabled());
}

#[test]
fn every_audio_tool_says_what_it_does_and_sends_it_after_a_yes() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    w.get_by_label("COPY").click();
    w.run();
    assert!(w.query_by_label("Go ahead").is_none(), "nothing is marked yet");
    let wave = w.get_by_label("Waveform").rect();
    let at = |x: f32| pos2(wave.left() + x, wave.center().y);
    drag_to(&mut w, at(400.0), at(200.0));
    // Two points of the window are 128 blocks.
    let span = Span { start: 12_800, end: 25_600 };
    pick(&mut w, "To track", "Track 3");
    pick(&mut w, "To V-Track", "V-Track 2");
    w.get_by_label("To at the recorder's position").click();
    w.run();
    fake.take();
    let (take, to, at) = (vt("t1v1"), vt("t3v2"), 2_756 * 75);
    for (tool, says, edit) in [
        ("COPY", "replaces what t3v2 has", Edit::Copy { from: take, span, to, at }),
        ("MOVE", "silent afterwards", Edit::Move { from: take, span, to, at }),
        ("INSERT", "moves later by 0:04.644", Edit::Insert { take, span }),
        ("CUT", "moves earlier by 0:04.644", Edit::Cut { take, span }),
        ("ERASE", "Nothing moves", Edit::Erase { take, span }),
        ("SWAP", "t1v1 and t3v2", Edit::Swap { a: take, b: to }),
        ("UNDO", "even when that was a recording", Edit::Undo),
        ("REDO", "Undo took back", Edit::Redo),
    ] {
        w.get_by_label(tool).click();
        w.run();
        w.get_by_label_contains(says);
        w.get_by_label("Cancel").click();
        w.run();
        assert_eq!(fake.take(), [], "{tool}");
        w.get_by_label(tool).click();
        w.run();
        w.get_by_label("Go ahead").click();
        w.run();
        assert_eq!(fake.take(), [Command::Edit { edit, confirmed: true }], "{tool}");
    }
}

#[test]
fn an_edit_is_read_back_and_its_end_is_shown() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    fake.take();
    let edit = |status| Some(EditState { number: 7, edit: Edit::Undo, status });
    fake.change(|s| (s.audio.edit, s.audio.wave) = (edit(EditStatus::Sent), None));
    (0..40).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()), [], "not before it is done");
    w.get_by_label_contains("Waiting for the recorder");
    w.get_by_label("REDO").click();
    w.run();
    assert!(w.query_by_label("Go ahead").is_none(), "one at a time");
    fake.change(|s| s.audio.edit = edit(EditStatus::Confirmed));
    (0..40).for_each(|_| w.step());
    assert_eq!(waves(&fake.take()).len(), 1, "the picture is from before");
    w.get_by_label_contains("confirmed the edit");

    // A question about the song before is dropped, and so is what was marked.
    w.get_by_label("UNDO").click();
    w.run();
    fake.change(|s| s.motion = Motion::Playing);
    w.run();
    w.get_by_label("Go ahead").click();
    w.run();
    fake.change(|s| (s.motion, s.epoch) = (Motion::Stopped, s.epoch + 1));
    w.run();
    assert!(w.query_by_label("Go ahead").is_none());
    assert!(!fake.take().iter().any(|c| matches!(c, Command::Edit { .. })));
}

#[test]
fn v_tracks_are_renamed_and_times_are_typed() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    fake.take();
    w.get_by_label("Name of the V-Track").focus();
    w.run();
    w.key_press_modifiers(Modifiers::COMMAND, Key::A);
    w.get_by_label("Name of the V-Track").type_text("Guitar solo");
    w.run();
    // Not while the recorder has not answered the edit before.
    let before = |status| Some(EditState { number: 3, edit: Edit::Undo, status });
    fake.change(|s| s.audio.edit = before(EditStatus::Sent));
    w.run();
    w.get_by_label("Rename").click();
    w.run();
    assert!(fake.take().is_empty() && w.query_by_label("Go ahead").is_none());
    fake.change(|s| s.audio.edit = before(EditStatus::Confirmed));
    w.run();
    w.get_by_label("Rename").click();
    w.run();
    let edits = |fake: &Fake| {
        let all = fake.take().into_iter();
        all.filter(|command| matches!(command, Command::Edit { .. })).collect::<Vec<_>>()
    };
    assert_eq!(edits(&fake), [], "like every edit, only after a yes");
    w.get_by_label("Go ahead").click();
    w.run();
    let edit = Edit::Rename { take: vt("t1v1"), name: "Guitar solo".into() };
    assert_eq!(edits(&fake), [Command::Edit { edit, confirmed: true }]);

    for (field, text) in [("End", "0:12.5"), ("Start", "2000b")] {
        w.get_by_label(field).focus();
        w.run();
        w.key_press_modifiers(Modifiers::COMMAND, Key::A);
        w.get_by_label(field).type_text(text);
        w.key_press(Key::Enter);
        w.run();
    }
    w.get_by_label("ERASE").click();
    w.run();
    w.get_by_label("Go ahead").click();
    w.run();
    let span = Span { start: 2000, end: 34_453 };
    assert_eq!(
        fake.take(),
        [Command::Edit { edit: Edit::Erase { take: vt("t1v1"), span }, confirmed: true }]
    );
}

#[test]
fn flags_move_and_the_wheel_zooms_around_the_pointer() {
    let fake = Fake::online();
    let mut w = audio_page(&fake);
    let wave = w.get_by_label("Waveform").rect();
    let x = |x: f32| pos2(wave.left() + x, wave.center().y);
    drag_to(&mut w, x(200.0), x(400.0));
    let end = w.get_by_label("End handle").rect().center();
    drag_to(&mut w, end, end + vec2(100.0, 0.0));
    let to = w.get_by_label("To handle").rect().center();
    drag_to(&mut w, to, to + vec2(600.0, 0.0));
    fake.take();
    // The block at 200 stays there, with half as many blocks in a point.
    let modifiers = Modifiers::NONE;
    w.event(Event::PointerMoved(x(200.0)));
    w.event(Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 1.0),
        source: MouseWheelSource::Unknown,
        phase: TouchPhase::Move,
        modifiers,
    });
    (0..40).for_each(|_| w.step());
    let read = waves(&fake.take());
    assert_eq!((read.len(), read[0].1, read[0].2), (1, 6_400, 64), "{read:?}");
    let start = w.get_by_label("Start handle").rect().left();
    assert!((start - x(200.0).x).abs() <= 1.0, "{start}");
    w.get_by_label("COPY").click();
    w.run();
    w.get_by_label("Go ahead").click();
    w.run();
    let sent = fake.take();
    let [Command::Edit { edit: Edit::Copy { span, at, .. }, .. }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(span.start, 12_800);
    assert!(span.end.abs_diff(32_000) <= 64 * 8, "{span:?}");
    assert!(at.abs_diff(38_400) <= 64 * 8, "{at}");
}

fn arrange_page(fake: &Fake) -> Harness<'static, Console> {
    let mut w = window(fake, 1600.0, 1.0);
    w.key_press(Key::Num6);
    w.run();
    w
}

/// Opens a song with these events: tick, status and two data bytes each.
fn open(fake: &Fake, bars: u16, events: &[(u32, u8, u8, u8)]) {
    let song: Song =
        serde_json::from_value(serde_json::json!({ "bars": bars, "bpm": 120, "events": events })).unwrap();
    let open = SongCommand::Open { name: None, song, moves: true, confirmed: true };
    fake.send(Command::Song(open)).unwrap();
    fake.take();
}

fn song_of(fake: &Fake) -> Arc<Song> {
    fake.state().session.song.clone()
}

/// The song's commands among what was sent.
fn wishes(fake: &Fake) -> Vec<SongCommand> {
    let song = |command| match command {
        Command::Song(wish) => Some(wish),
        _ => None,
    };
    fake.take().into_iter().filter_map(song).collect()
}

fn note(start: u32, length: u32, key: u8, velocity: u8) -> Note {
    Note { start, length, channel: 0, key, velocity }
}

fn press(w: &mut Harness<'_, Console>, keys: &[Key]) {
    for key in keys {
        w.key_press(*key);
        w.run();
    }
}

fn click_at(w: &mut Harness<'_, Console>, at: Pos2) {
    let modifiers = Modifiers::NONE;
    w.event(Event::PointerMoved(at));
    w.step();
    for pressed in [true, false] {
        w.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers });
        w.step();
    }
}

fn shown(w: &Harness<'_, Console>, label: &str) -> bool {
    w.query_by_label(label).is_some()
}

#[test]
fn the_bars_show_the_song_and_lead_into_its_notes() {
    let fake = Fake::online();
    let events =
        [(0, 0x90, 60, 100), (0, 0xB1, 7, 90), (24, 0x80, 60, 0), (24, 0x90, 64, 80), (40, 0x80, 64, 0)];
    let later = [(96, 0x92, 64, 90), (108, 0x82, 64, 0)];
    open(&fake, 4, &[&events[..], &later[..]].concat());
    let mut w = arrange_page(&fake);
    for label in [
        "Channel 1, bar 1: 2 notes",
        "Channel 2, bar 1: no notes, other events",
        "Channel 3, bar 2: 1 note",
        "Channel 16, bar 4: empty",
    ] {
        assert!(shown(&w, label), "{label}");
    }
    assert!(shown(&w, "C4 at 1.1.00, 24 ticks, velocity 100"));
    assert!(shown(&w, "E4 at 1.2.00, 16 ticks, velocity 80"));
    // Another bar and channel, by a click.
    w.get_by_label("Channel 3, bar 2: 1 note").click();
    w.run();
    assert!(shown(&w, "E4 at 2.1.00, 12 ticks, velocity 90"));
    assert!(!shown(&w, "C4 at 1.1.00, 24 ticks, velocity 100"));
    // And back by the keyboard.
    press(&mut w, &[Key::ArrowLeft, Key::ArrowUp, Key::ArrowUp]);
    assert!(shown(&w, "C4 at 1.1.00, 24 ticks, velocity 100"));
    assert!(wishes(&fake).is_empty(), "looking changes nothing");
    // A click on the ruler is where the song plays from.
    let ruler = w.get_by_label("Play from this bar").rect();
    click_at(&mut w, ruler.left_center() + vec2(75.0, 0.0));
    assert_eq!(wishes(&fake), [SongCommand::Locate { tick: 192 }]);
    assert_eq!(fake.state().session.position, 192);
}

#[test]
fn notes_are_struck_moved_stretched_and_removed_with_the_pointer() {
    let fake = Fake::online();
    let mut w = arrange_page(&fake);
    press(&mut w, &[Key::Enter, Key::Enter]);
    let first = note(0, 6, 60, 100);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![], add: vec![first] }]);
    let roll = w.get_by_label("Piano roll").rect();
    // Two bars are in view at this width.
    let tick = roll.width() / 192.0;
    let at = w.get_by_label("C4 at 1.1.00, 6 ticks, velocity 100").rect().center();

    // A quarter later and a key higher.
    let place = at + vec2(24.0 * tick, -12.0);
    click_at(&mut w, place);
    let second = note(24, 6, 61, 100);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![], add: vec![second] }]);

    drag_to(&mut w, place, place + vec2(12.0 * tick, 24.0));
    let moved = note(36, 6, 59, 100);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![second], add: vec![moved] }]);

    let end = w.get_by_label("B3 at 1.2.12, 6 ticks, velocity 100").rect().right_center() - vec2(2.0, 0.0);
    drag_to(&mut w, end, end + vec2(6.0 * tick, 0.0));
    let longer = note(36, 12, 59, 100);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![moved], add: vec![longer] }]);

    let stem = w.get_by_label("Velocity of B3 at 1.2.12, 12 ticks, velocity 100").rect();
    drag_to(&mut w, stem.center_bottom() - vec2(0.0, 4.0), stem.center());
    let sent = wishes(&fake);
    let [SongCommand::Notes { remove, add }] = &sent[..] else { panic!("{sent:?}") };
    assert_eq!(remove[..], [longer]);
    assert!(matches!(add[..], [Note { start: 36, length: 12, key: 59, velocity: 62..=66, .. }]), "{add:?}");
    let softer = add[0];

    // The field changes the selected note, once.
    w.get_by_label("Velocity").focus();
    w.run();
    w.key_press_modifiers(Modifiers::COMMAND, Key::A);
    w.get_by_label("Velocity").type_text("120");
    w.key_press(Key::Enter);
    w.run();
    let loud = Note { velocity: 120, ..softer };
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![softer], add: vec![loud] }]);

    let at = w.get_by_label("B3 at 1.2.12, 12 ticks, velocity 120").rect().center();
    click_at(&mut w, at);
    click_at(&mut w, at);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![loud], add: vec![] }]);
    assert_eq!(song_of(&fake).notes(0, 0, 96), [first]);
}

#[test]
fn the_keyboard_writes_notes_and_bars() {
    let fake = Fake::online();
    let mut w = arrange_page(&fake);
    press(&mut w, &[Key::Enter]);
    press(&mut w, &[Key::ArrowRight; 4]);
    press(&mut w, &[Key::ArrowUp, Key::ArrowUp]);
    w.key_press_modifiers(Modifiers::SHIFT, Key::ArrowUp);
    w.run();
    press(&mut w, &[Key::Enter]);
    let struck = note(24, 6, 74, 100);
    assert_eq!(wishes(&fake), [SongCommand::Notes { remove: vec![], add: vec![struck] }]);
    assert!(shown(&w, "D5 at 1.2.00, 6 ticks, velocity 100"));

    press(&mut w, &[Key::CloseBracket, Key::Plus, Key::Minus, Key::Minus]);
    let changes = wishes(&fake);
    let last = Note { length: 12, velocity: 100, ..struck };
    assert_eq!(changes.len(), 4, "{changes:?}");
    assert_eq!(changes[0], SongCommand::Notes { remove: vec![struck], add: vec![last] });
    assert_eq!(song_of(&fake).notes(0, 0, 96), [Note { velocity: 92, ..last }]);

    // Enter on a note takes it out again.
    press(&mut w, &[Key::Enter]);
    assert_eq!(song_of(&fake).notes(0, 0, 96), []);
    press(&mut w, &[Key::PageDown, Key::Enter]);
    assert_eq!(song_of(&fake).notes(0, 0, 400), [note(120, 6, 74, 92)]);
    press(&mut w, &[Key::ArrowLeft, Key::Delete]);
    assert_eq!(song_of(&fake).notes(0, 0, 400).len(), 1, "the keyboard is on no note now");
    fake.take();

    // Out of the notes, and on with whole bars.
    press(&mut w, &[Key::Escape, Key::ArrowRight, Key::C, Key::ArrowRight, Key::ArrowRight, Key::V]);
    let sent = wishes(&fake);
    assert!(matches!(&sent[..], [SongCommand::Paste { bar: 3, .. }]), "{sent:?}");
    assert_eq!(song_of(&fake).notes(0, 288, 384), [note(312, 6, 74, 92)]);
    assert!(shown(&w, "Channel 1, bar 4: 1 note"));
    // A bar that holds something is not pasted over.
    press(&mut w, &[Key::V]);
    assert!(shown(&w, "That bar has notes or other events. Clear it first."));
    press(&mut w, &[Key::Delete]);
    assert_eq!(wishes(&fake)[1..], [SongCommand::ClearBar { bar: 3 }]);
    assert!(shown(&w, "Channel 1, bar 4: empty"));
    w.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    w.run();
    assert!(shown(&w, "Channel 1, bar 4: 1 note"));
    w.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    w.run();
    assert!(shown(&w, "Channel 1, bar 4: empty"));
    assert_eq!(wishes(&fake), [SongCommand::Undo, SongCommand::Redo]);
    press(&mut w, &[Key::L]);
    assert_eq!(wishes(&fake), [SongCommand::Locate { tick: 288 }]);
}

#[test]
fn tempo_length_loop_capture_and_clock_reach_the_song() {
    let fake = Fake::online();
    let mut w = arrange_page(&fake);
    for (field, text) in [("Tempo", "96"), ("Bars", "12")] {
        w.get_by_label(field).focus();
        w.run();
        w.key_press_modifiers(Modifiers::COMMAND, Key::A);
        w.get_by_label(field).type_text(text);
        w.key_press(Key::Enter);
        w.run();
    }
    assert_eq!(wishes(&fake), [SongCommand::Tempo { bpm: 96 }, SongCommand::Bars { bars: 12 }]);
    assert!(shown(&w, "Channel 1, bar 12: empty"));
    for name in ["Loop:", "Capture:", "Mixer moves:"] {
        w.get_by_label_contains(name).click();
        w.run();
    }
    w.get_by_label("Clock: computer").click();
    w.run();
    w.get_by_label("Clock: recorder").click();
    w.run();
    assert_eq!(
        wishes(&fake),
        [
            SongCommand::Loop { on: true },
            SongCommand::Capture { on: true },
            SongCommand::Moves { on: false },
            SongCommand::Clock { source: Clock::Recorder },
        ]
    );
    assert!(shown(&w, "Clock: recorder"));
    w.get_by_label_contains("Play the song").click();
    w.run();
    assert_eq!(fake.state().session.playback, Playback::Playing);
    // The length and the clock stay while it plays.
    w.get_by_label("Bars").focus();
    w.run();
    w.key_press_modifiers(Modifiers::COMMAND, Key::A);
    w.get_by_label("Bars").type_text("3");
    w.key_press(Key::Enter);
    w.run();
    assert_eq!(song_of(&fake).bars(), 12);
    w.get_by_label_contains("Play the song").click();
    w.run();
    assert_eq!(wishes(&fake), [SongCommand::Play, SongCommand::Stop]);
}

#[test]
fn space_plays_the_song_alone_only_without_a_recorder() {
    let fake = Fake::online();
    let mut w = arrange_page(&fake);
    press(&mut w, &[Key::Space]);
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    w.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    w.run();
    assert_eq!(fake.take(), [Command::Song(SongCommand::Play)]);
    w.key_press_modifiers(Modifiers::SHIFT, Key::Space);
    w.run();
    assert_eq!(fake.take(), [Command::Song(SongCommand::Stop)]);

    fake.change(|s| s.link = Link::Lost);
    w.run();
    press(&mut w, &[Key::Space]);
    assert_eq!(fake.take(), [Command::Song(SongCommand::Play)]);
    // The page is not covered by the missing recorder.
    assert!(shown(&w, "Piano roll") && !shown(&w, "No connection"));
}

#[test]
fn a_song_is_saved_and_opened_and_its_changes_are_not_lost_unasked() {
    let test = "songs";
    let _ = std::fs::remove_dir_all(folder(test));
    let fake = Fake::online();
    let mut w = window_in(test, &fake, 1600.0, 1.0);
    press(&mut w, &[Key::Num6, Key::Enter, Key::Enter]);
    assert!(shown(&w, "Not saved."));
    w.get_by_label("Song").focus();
    w.run();
    w.get_by_label("Song").type_text("First take");
    w.run();
    fake.take();
    w.get_by_label("Save").click();
    w.run();
    let saved = song_of(&fake);
    let revision = fake.state().session.revision;
    assert_eq!(wishes(&fake), [SongCommand::Saved { name: "First take".into(), revision }]);
    let file = folder(test).join("songs/First take.mid");
    assert_eq!(std::fs::read(&file).unwrap(), saved.to_midi());
    assert!(!shown(&w, "Not saved.") && shown(&w, "Saved as First take."));

    // Another note, and a new song only after a yes.
    let roll = w.get_by_label("Piano roll").rect();
    let at = w.get_by_label("C4 at 1.1.00, 6 ticks, velocity 100").rect().center();
    click_at(&mut w, at + vec2(roll.width() / 192.0 * 12.0, 0.0));
    w.run();
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(0, 6, 60, 100), note(12, 6, 60, 100)]);
    assert!(shown(&w, "Not saved."));
    fake.take();
    w.get_by_label("New").click();
    w.run();
    assert!(shown(&w, "Start a new song?"));
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    w.key_press_modifiers(Modifiers::COMMAND, Key::S);
    w.run();
    assert_eq!(std::fs::read(&file).unwrap(), song_of(&fake).to_midi());
    assert_eq!(std::fs::read(file.with_extension("bak")).unwrap(), saved.to_midi());
    press(&mut w, &[Key::Enter]);
    fake.take();
    w.get_by_label("New").click();
    w.run();
    w.get_by_label("Discard the changes").click();
    w.run();
    assert_eq!(wishes(&fake), [SongCommand::New { confirmed: true }]);
    assert_eq!(*song_of(&fake), Song::default());

    w.get_by_label("Open...").click();
    w.run();
    w.get_by_label("First take").click();
    w.run();
    let sent = wishes(&fake);
    let [SongCommand::Open { name: Some(name), song, moves: true, confirmed: false }] = &sent[..] else {
        panic!("{sent:?}")
    };
    assert_eq!((name.as_str(), song.notes(0, 0, 96).len()), ("First take", 2));
    assert_eq!(*song_of(&fake), *song);
    assert!(shown(&w, "C4 at 1.1.00, 6 ticks, velocity 100"));

    // A song that leaves the recorder's mixer alone is opened that way again.
    fake.send(Command::Song(SongCommand::Moves { on: false })).unwrap();
    fake.send(Command::Song(SongCommand::Bars { bars: 129 })).unwrap();
    w.run();
    w.key_press_modifiers(Modifiers::COMMAND, Key::S);
    w.run();
    assert!(std::fs::read(file.with_extension("moves")).unwrap().starts_with(b"off "));
    assert!(shown(&w, "The Atari opens songs of up to 128 bars. This one has 129."));
    fake.take();
    w.get_by_label("Open...").click();
    w.run();
    w.get_by_label("First take").click();
    w.run();
    let sent = wishes(&fake);
    assert!(matches!(&sent[..], [SongCommand::Open { moves: false, .. }]), "{sent:?}");
    fake.send(Command::Song(SongCommand::Moves { on: true })).unwrap();
    w.run();
    w.key_press_modifiers(Modifiers::COMMAND, Key::S);
    w.run();
    assert!(std::fs::read(file.with_extension("moves")).unwrap().starts_with(b"on "));
    let _ = std::fs::remove_dir_all(folder(test));
}

#[test]
fn ports_for_synthesizers_and_the_keyboard_are_chosen() {
    let fake = Fake::online();
    fake.change(|s| {
        s.ports.outputs = vec!["D-20".into(), "Juno-60".into()];
        s.ports.inputs = vec!["Keys".into()];
    });
    let mut w = arrange_page(&fake);
    w.get_by_label("Channel 2 plays on: Recorder's port").click();
    w.run();
    w.get_by_label("Juno-60").click();
    w.run();
    assert_eq!(fake.take(), [Command::Synth { channel: 1, port: Some("Juno-60".into()) }]);
    fake.change(|s| s.ports.outputs.truncate(1));
    w.run();
    w.get_by_label("Channel 2 plays on: Juno-60, not plugged in").click();
    w.run();
    w.get_by_label("Recorder's port").click();
    w.run();
    assert_eq!(fake.take(), [Command::Synth { channel: 1, port: None }]);
    w.get_by_label("Keyboard: Recorder's port").click();
    w.run();
    w.get_by_label("Keys").click();
    w.run();
    assert_eq!(fake.take(), [Command::Keyboard { port: Some("Keys".into()) }]);
    assert!(shown(&w, "Keyboard: Keys"));
    fake.change(|s| s.ports.troubles = vec!["Juno-60 cannot be opened.".into()]);
    w.run();
    assert!(shown(&w, "Juno-60 cannot be opened."));
}

#[test]
fn a_low_window_shows_the_bars_or_the_notes() {
    let fake = Fake::online();
    let mut w = window_of("none", &fake, vec2(1000.0, 470.0), 1.0);
    press(&mut w, &[Key::Num6]);
    assert!(shown(&w, "Channel 16, bar 1: empty") && !shown(&w, "Piano roll"));
    press(&mut w, &[Key::Enter]);
    assert!(!shown(&w, "Channel 16, bar 1: empty") && shown(&w, "Piano roll"));
    w.get_by_label("Back to the bars").click();
    w.run();
    assert!(shown(&w, "Channel 16, bar 1: empty") && !shown(&w, "Piano roll"));
}

#[test]
fn a_song_is_not_saved_over_another_one_unasked() {
    let test = "song-over";
    let _ = std::fs::remove_dir_all(folder(test));
    let fake = Fake::online();
    let files = SongFiles::at(folder(test).join("songs"));
    let mut w = window_in(test, &fake, 1600.0, 1.0);
    press(&mut w, &[Key::Num6, Key::Enter, Key::Enter]);
    let first = song_of(&fake);
    let path = files.save("Previous", &first, true).unwrap();
    let on_disk = |path: &std::path::Path| SongFiles::read(path).unwrap().song;
    let name = |w: &mut Harness<'_, Console>, text: &str| {
        w.get_by_label("Song").focus();
        w.run();
        w.get_by_label("Song").type_text(text);
        w.run();
    };
    let click = |w: &mut Harness<'_, Console>, label: &str| {
        w.get_by_label(label).click();
        w.run();
    };
    // A name that was typed goes with the song it was typed for.
    name(&mut w, "Previous");
    click(&mut w, "New");
    click(&mut w, "Discard the changes");
    assert_eq!(*song_of(&fake), Song::default());
    fake.take();
    w.key_press_modifiers(Modifiers::COMMAND, Key::S);
    w.run();
    assert!(shown(&w, "Give the song a name first.") && wishes(&fake).is_empty());
    assert_eq!(on_disk(&path), *first);

    // Under the name of another song only after a yes.
    name(&mut w, "Previous");
    click(&mut w, "Save");
    assert!(shown(&w, "Replace \"Previous\"?"));
    assert!(shown(&w, "Another song is saved under this name. It would be replaced."));
    click(&mut w, "Cancel");
    assert!(!shown(&w, "Replace \"Previous\"?") && wishes(&fake).is_empty());
    assert_eq!(on_disk(&path), *first);
    w.key_press_modifiers(Modifiers::COMMAND, Key::S);
    w.run();
    click(&mut w, "Replace");
    let revision = fake.state().session.revision;
    assert_eq!(wishes(&fake), [SongCommand::Saved { name: "Previous".into(), revision }]);
    assert_eq!((on_disk(&path), on_disk(&path.with_extension("bak"))), (Song::default(), (*first).clone()));
    assert!(shown(&w, "Saved as Previous."));

    // Its own file is saved again without a question.
    press(&mut w, &[Key::Enter, Key::Enter]);
    fake.take();
    click(&mut w, "Save");
    assert!(!shown(&w, "Replace \"Previous\"?"));
    assert_eq!(on_disk(&path), *song_of(&fake));
    assert_eq!(wishes(&fake).len(), 1);
}

#[test]
fn a_question_about_a_song_that_changed_meanwhile_is_taken_back() {
    let fake = Fake::online();
    let mut w = arrange_page(&fake);
    press(&mut w, &[Key::Enter, Key::Enter]);
    w.get_by_label("New").click();
    w.run();
    assert!(shown(&w, "Start a new song?"));
    // Another desk starts a song and puts a note into it.
    fake.send(Command::Song(SongCommand::New { confirmed: true })).unwrap();
    fake.send(Command::Song(SongCommand::Notes { remove: vec![], add: vec![note(12, 6, 64, 70)] })).unwrap();
    w.run();
    fake.take();
    assert!(!shown(&w, "Start a new song?"));
    assert!(shown(&w, "The song changed meanwhile. Nothing was discarded."));
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(12, 6, 64, 70)]);
    // Asked again, it is about this one.
    w.get_by_label("New").click();
    w.run();
    w.get_by_label("Discard the changes").click();
    w.run();
    assert_eq!(wishes(&fake), [SongCommand::New { confirmed: true }]);
}

#[test]
fn a_click_on_a_note_without_length_changes_nothing() {
    let fake = Fake::online();
    open(&fake, 4, &[(0, 0x90, 60, 100), (0, 0x80, 60, 0)]);
    let original = song_of(&fake);
    let mut w = arrange_page(&fake);
    fake.take();
    w.get_by_label("C4 at 1.1.00, 0 ticks, velocity 100").click();
    w.run();
    assert!(wishes(&fake).is_empty() && !fake.state().session.unsaved);
    // Louder is asked for, and the length stays as it is.
    press(&mut w, &[Key::Plus]);
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(0, 0, 60, 108)]);
    // Shorter than nothing it does not get, longer it does.
    press(&mut w, &[Key::OpenBracket]);
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(0, 0, 60, 108)]);
    press(&mut w, &[Key::CloseBracket]);
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(0, 6, 60, 108)]);
    assert_ne!(*song_of(&fake), *original);
}

#[test]
fn a_note_from_the_bar_before_is_changed_only_there() {
    let fake = Fake::online();
    open(&fake, 4, &[(0, 0x90, 60, 100), (96, 0xB1, 1, 5), (180, 0x80, 60, 0)]);
    let original = song_of(&fake);
    let mut w = arrange_page(&fake);
    // The bar is not empty, and nothing can be pasted there.
    assert!(!original.is_bar_empty(1));
    assert!(
        shown(&w, "Channel 1, bar 1: 1 note") && shown(&w, "Channel 1, bar 2: a note from before sounds on")
    );
    assert!(shown(&w, "Channel 1, bar 3: empty") && shown(&w, "Channel 2, bar 2: no notes, other events"));
    fake.take();
    // On the note, in the bar after the one it begins in.
    press(&mut w, &[Key::ArrowRight, Key::Enter, Key::Enter, Key::Delete, Key::Plus, Key::CloseBracket]);
    assert_eq!((wishes(&fake), song_of(&fake)), (vec![], original.clone()));
    // Where it begins, Enter takes it away.
    press(&mut w, &[Key::PageUp, Key::Enter]);
    assert!(song_of(&fake).notes(0, 0, 384).is_empty());
}

#[test]
fn notes_are_dragged_without_a_recorder_and_a_fader_is_let_go() {
    let fake = Fake::online();
    fake.change(|s| s.link = Link::Lost);
    open(&fake, 4, &[(0, 0x90, 60, 100), (6, 0x80, 60, 0)]);
    let mut w = arrange_page(&fake);
    let at = w.get_by_label("C4 at 1.1.00, 6 ticks, velocity 100").rect().center();
    let tick = w.get_by_label("Piano roll").rect().width() / 192.0;
    drag_to(&mut w, at, at + vec2(24.0 * tick, 0.0));
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(24, 6, 60, 100)]);
    // A note that is held when the recorder goes or comes is held on.
    let at = w.get_by_label("C4 at 1.2.00, 6 ticks, velocity 100").rect().center();
    let modifiers = Modifiers::NONE;
    let button =
        |pressed, pos| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    w.event(Event::PointerMoved(at));
    w.step();
    w.event(button(true, at));
    w.step();
    w.event(Event::PointerMoved(at + vec2(12.0 * tick, 0.0)));
    w.step();
    fake.change(|s| s.link = Link::Online);
    w.step();
    w.event(Event::PointerMoved(at + vec2(24.0 * tick, 0.0)));
    w.step();
    w.event(button(false, at + vec2(24.0 * tick, 0.0)));
    w.run();
    assert_eq!(song_of(&fake).notes(0, 0, 96), [note(48, 6, 60, 100)]);
}

#[test]
fn delete_takes_the_note_the_keyboard_came_to() {
    let fake = Fake::online();
    open(&fake, 8, &[(0, 0x90, 60, 100), (384, 0x90, 64, 100), (390, 0x80, 64, 0), (700, 0x80, 60, 0)]);
    let mut w = window(&fake, 1000.0, 1.0);
    press(&mut w, &[Key::Num6, Key::Enter]);
    // Four bars on, into the next view, and up to the E.
    press(&mut w, &[Key::PageDown, Key::PageDown, Key::PageDown, Key::PageDown]);
    press(&mut w, &[Key::ArrowUp, Key::ArrowUp, Key::ArrowUp, Key::ArrowUp]);
    assert!(shown(&w, "E4 at 5.1.00, 6 ticks, velocity 100"));
    fake.take();
    press(&mut w, &[Key::Delete]);
    assert_eq!(song_of(&fake).notes(0, 0, 768), [note(0, 700, 60, 100)]);
    // Back down on the long note from the first bar, Delete does nothing.
    press(&mut w, &[Key::ArrowDown, Key::ArrowDown, Key::ArrowDown, Key::ArrowDown, Key::Delete]);
    assert_eq!(song_of(&fake).notes(0, 0, 768), [note(0, 700, 60, 100)]);
}

#[test]
fn delete_takes_the_note_of_the_view_the_keyboard_came_into() {
    let fake = Fake::online();
    open(&fake, 4, &[(192, 0x90, 60, 100), (198, 0x80, 60, 0)]);
    let mut w = arrange_page(&fake);
    press(&mut w, &[Key::Enter, Key::PageDown, Key::PageDown]);
    assert!(shown(&w, "C4 at 3.1.00, 6 ticks, velocity 100"));
    press(&mut w, &[Key::Delete]);
    assert!(song_of(&fake).events().is_empty());
}

#[test]
fn of_a_long_song_only_the_bars_in_view_are_drawn() {
    let fake = Fake::online();
    fake.send(Command::Song(SongCommand::Bars { bars: 999 })).unwrap();
    let mut w = arrange_page(&fake);
    assert!(shown(&w, "Channel 1, bar 1: empty") && !shown(&w, "Channel 1, bar 999: empty"));
    press(&mut w, &[Key::End]);
    assert!(!shown(&w, "Channel 1, bar 1: empty") && shown(&w, "Channel 1, bar 999: empty"));
    let cells = w.query_all_by_label_contains("Channel 1, bar ").count();
    assert!((30..70).contains(&cells), "{cells}");
    // The notes follow, and end with the song.
    assert!(shown(&w, "Piano roll"));
}

fn session_page(test: &str, fake: &Fake) -> Harness<'static, Console> {
    let mut w = window_in(test, fake, 1600.0, 1.0);
    w.key_press(Key::Num7);
    w.run();
    fake.take();
    w
}

/// As on the Atari, whose views of the settings and of the song read them
/// when they open.
#[test]
fn the_session_page_reads_what_it_shows_when_it_is_opened() {
    let fake = Fake::online();
    let mut w = window(&fake, 1600.0, 1.0);
    assert_eq!(fake.take(), []);
    for _ in 0..2 {
        press(&mut w, &[Key::Num7]);
        w.run();
        assert_eq!(fake.take(), [Command::ReadSetup, Command::ReadSong], "once each time");
        press(&mut w, &[Key::Num1]);
        assert_eq!(fake.take(), []);
    }
    // Nobody is there to be asked. The page asks when there is.
    fake.change(|s| s.link = Link::Silent);
    press(&mut w, &[Key::Num7]);
    assert_eq!(fake.take(), []);
    fake.change(|s| s.link = Link::Online);
    w.run();
    assert_eq!(fake.take(), [Command::ReadSetup, Command::ReadSong]);
}

fn settings(state: &mut State, values: [u8; 7]) {
    state.setup = values.map(Value::Reported);
}

#[test]
fn the_session_page_shows_the_recorder_and_reads_what_it_is_asked_for() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    for label in ["Model: --", "Reply ID: --", "Sending to ID: --", "Title: Tape 7", "Songs on the disk: --"]
    {
        assert!(shown(&w, label), "{label}");
    }
    for setting in Setup::ALL {
        assert!(shown(&w, &format!("{}: --", setting.name())), "{setting:?}");
    }
    let commands = [
        ("Identify", Command::Identify),
        ("Read settings", Command::ReadSetup),
        ("Read song", Command::ReadSong),
        ("Read mixer", Command::ReadMixer),
    ];
    for (button, command) in commands {
        w.get_by_label(button).click();
        w.run();
        assert_eq!(fake.take(), [command], "{button}");
    }
    fake.change(|s| {
        s.identity =
            Some(Identity { device: 16, maker: 0x41, family: [0x0E, 0x01], version: [0, 1, 2, 0x1F] });
        s.device_known = true;
        s.songs = Some(4);
        settings(s, [16, 0, 1, 1, 1, 2, 1]);
    });
    w.run();
    let rows = ["Model: Roland VS-1680", "Reply ID: 17", "Version: 00 01 02 1F", "Sending to ID: 17"];
    let read = ["Device ID: 17", "MIDI OUT/THRU: Out", "SysEx receive: On", "SysEx transmit: On"];
    let more = ["Mixer control: C.C.", "MMC mode: Slave", "Sync generator: MTC", "Songs on the disk: 4"];
    for label in rows.into_iter().chain(read).chain(more) {
        assert!(shown(&w, label), "{label}");
    }
    // Something else answers on this port.
    fake.change(|s| {
        s.identity = Some(Identity { device: 3, maker: 0x41, family: [0x0E, 0x02], version: [0; 4] })
    });
    w.run();
    assert!(shown(&w, "Model: not a VS-1680") && shown(&w, "Reply ID: 4"));
    assert_eq!(fake.take(), []);
}

#[test]
fn the_sync_generator_changes_only_after_a_yes_and_only_at_rest() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    // What the recorder sends now is not known: nothing is offered.
    w.get_by_label("Send MIDI clock").click();
    w.run();
    assert!(!shown(&w, "Send MIDI clock?"));
    fake.change(|s| settings(s, [16, 0, 1, 1, 1, 2, 1]));
    w.run();
    // It sends MTC already.
    w.get_by_label("Send MTC").click();
    w.run();
    assert!(!shown(&w, "Send MTC?"));

    w.get_by_label("Send MIDI clock").click();
    w.run();
    assert!(shown(&w, "Send MIDI clock?"));
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);

    fake.change(|s| s.motion = Motion::Playing);
    w.get_by_label("Send MIDI clock").click();
    w.run();
    w.get_by_label("Change").click();
    w.run();
    assert_eq!(fake.take(), [], "not while the recorder runs");
    fake.change(|s| s.motion = Motion::Stopped);
    w.run();
    w.get_by_label("Change").click();
    w.run();
    assert_eq!(fake.take(), [Command::Sync { generator: SyncGen::Clock, confirmed: true }]);
    assert!(!shown(&w, "Send MIDI clock?"));
}

#[test]
fn the_song_on_the_recorder_is_renamed_only_after_a_yes() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    let write = |w: &mut Harness<'_, Console>, title: &str| {
        w.get_by_label("Rename...").click();
        w.run();
        w.get_by_label("New title").focus();
        w.run();
        w.get_by_label("New title").type_text(title);
        w.run();
        w.get_by_label("Write title").click();
        w.run();
    };
    // The recorder's titles have no such letter.
    write(&mut w, "Für 7");
    assert!(!shown(&w, "Rename \"Tape 7\"?"));
    assert!(w.get_by_label("Write title").accesskit_node().is_disabled());
    w.get_by_label("New title").focus();
    w.run();
    press(&mut w, &[Key::Enter]);
    assert!(!shown(&w, "Rename \"Tape 7\"?"), "nor with Enter");
    w.get_by_label("Rename...").click();
    w.run();
    assert!(!shown(&w, "New title"), "the same button puts the field away");

    // Digits that open pages elsewhere are text in the field.
    write(&mut w, "Take 1 of 23 and more");
    assert!(shown(&w, "Rename \"Tape 7\"?"), "the field takes 12 characters");
    assert!(shown(&w, "The song on the recorder gets the title \"Take 1 of 23\"."));
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    assert!(!w.get_by_label("Write title").accesskit_node().is_disabled());
    w.get_by_label("New title").focus();
    w.run();
    press(&mut w, &[Key::Enter]);
    assert!(shown(&w, "Rename \"Tape 7\"?"), "Enter writes the title too");
    fake.change(|s| s.motion = Motion::Playing);
    w.run();
    w.get_by_label("Rename").click();
    w.run();
    assert_eq!(fake.take(), [], "not while the recorder runs");
    fake.change(|s| s.motion = Motion::Stopped);
    w.run();
    w.get_by_label("Rename").click();
    w.run();
    let renamed =
        Command::RenameSong { from: "Tape 7".into(), title: "Take 1 of 23".into(), confirmed: true };
    assert_eq!(fake.take(), [renamed]);
    assert!(!shown(&w, "New title") && !shown(&w, "Rename \"Tape 7\"?"));
}

/// The question names the song. With another one on the recorder it is not
/// the question that was read.
#[test]
fn a_question_about_a_title_that_changed_meanwhile_is_taken_back() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    w.get_by_label("Rename...").click();
    w.run();
    w.get_by_label("New title").focus();
    w.run();
    w.get_by_label("New title").type_text("Mine");
    w.run();
    w.get_by_label("Write title").click();
    w.run();
    assert!(shown(&w, "Rename \"Tape 7\"?"));
    fake.change(|s| s.song = Some("Other".into()));
    w.run();
    assert!(!shown(&w, "Rename \"Tape 7\"?") && !shown(&w, "Rename"));
    assert!(shown(&w, "The recorder has another song now. Nothing was renamed."));
    assert_eq!(fake.take(), []);
}

#[test]
fn a_locator_is_recalled_at_once_and_stored_only_after_a_yes() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    w.get_by_label("Recall locator 3").click();
    w.run();
    assert_eq!(fake.take(), [Command::Transport { action: Mmc::Recall(2), confirmed: false }]);
    w.get_by_label("Store locator 8").click();
    w.run();
    assert!(shown(&w, "Store locator 8?"));
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    w.get_by_label("Store locator 1").click();
    w.run();
    w.get_by_label("Store").click();
    w.run();
    assert_eq!(fake.take(), [Command::Transport { action: Mmc::Store(0), confirmed: true }]);
    assert!(!shown(&w, "Store locator 1?"));
}

#[test]
fn a_mix_is_saved_and_recalled_after_a_yes_with_the_one_from_before_kept() {
    let _ = std::fs::remove_dir_all(folder("mix"));
    let fake = Fake::online();
    let levels: [u8; 16] = std::array::from_fn(|i| 40 + i as u8);
    let set = |fake: &Fake, levels: [u8; 16], pan: u8| {
        fake.change(|s| {
            for (i, level) in levels.into_iter().enumerate() {
                s.strips[i][Param::Level] = Value::Reported(level);
                s.strips[i][Param::Pan] = Value::Reported(pan);
            }
        });
    };
    set(&fake, levels, 30);
    let saved = Mix { levels, pans: [30; 16] };
    let mut w = session_page("mix", &fake);
    let files = MixFiles::at(folder("mix").join("mixes"));
    assert!(w.get_by_label("Save mix").accesskit_node().is_disabled(), "not without a name");
    w.get_by_label("Save mix").click();
    w.run();
    assert_eq!(files.names(), Ok(vec![]));
    w.get_by_label("Mix name").focus();
    w.run();
    w.get_by_label("Mix name").type_text("Rough 7");
    w.run();
    w.get_by_label("Save mix").click();
    w.run();
    assert!(shown(&w, "Saved as \"Rough 7\"."));
    assert_eq!(files.load("Rough 7", 16), Ok(saved));
    assert_eq!(fake.take(), []);

    let ask = |w: &mut Harness<'_, Console>| {
        w.get_by_label("Recall mix...").click();
        w.run();
        w.get_by_label("Rough 7").click();
        w.run();
    };
    set(&fake, [100; 16], 64);
    w.run();
    ask(&mut w);
    assert!(shown(&w, "Recall \"Rough 7\"?"));
    w.get_by_label("Cancel").click();
    w.run();
    assert_eq!(fake.take(), []);
    assert_eq!(files.names(), Ok(vec!["Rough 7".to_owned()]));

    fake.change(|s| s.record = Record::Pressed);
    ask(&mut w);
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [], "not while the recorder records");
    fake.change(|s| s.record = Record::Off);
    w.run();
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer], "the mix from now is read first");
    fake.change(|s| s.reading = false);
    w.run();
    assert_eq!(fake.take(), [Command::RecallMix { mix: saved, confirmed: true }]);
    assert_eq!(files.load("Before recall 1", 16), Ok(Mix { levels: [100; 16], pans: [64; 16] }));
    assert!(shown(&w, "The mix from before is saved as \"Before recall 1\"."));
    // What the recorder made of it is told beside that, whatever it is.
    for (status, text) in [
        (TaskStatus::Running, "Mix of levels and pans: waiting for the recorder."),
        (TaskStatus::Different, "Mix of levels and pans: the recorder has something else."),
    ] {
        // The fake gives every command the number 0.
        fake.change(|s| s.task = Some(Task { number: 0, kind: TaskKind::Mix, status }));
        w.run();
        assert!(shown(&w, text), "{text}");
        assert!(shown(&w, "The mix from before is saved as \"Before recall 1\"."));
    }

    // A level that nobody knows is in no mix, saved or kept.
    fake.change(|s| s.strips[5][Param::Level] = Value::Unknown);
    w.run();
    w.get_by_label("Save mix").click();
    w.run();
    assert_eq!(files.load("Rough 7", 16), Ok(saved));
    ask(&mut w);
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    fake.change(|s| s.reading = false);
    w.run();
    assert_eq!(fake.take(), []);
    assert_eq!(files.names().unwrap().len(), 2);
    assert!(shown(&w, "The recorder did not report all levels and pans. Nothing was recalled."));
    assert!(
        shown(&w, "Mix of levels and pans: the recorder has something else."),
        "and the last result stays"
    );
    std::fs::remove_dir_all(folder("mix")).unwrap();
}

/// Opens the question about a saved mix.
fn ask_recall(w: &mut Harness<'_, Console>, name: &str) {
    w.get_by_label("Recall mix...").click();
    w.run();
    w.get_by_label(name).click();
    w.run();
    assert!(shown(w, &format!("Recall \"{name}\"?")));
}

/// The mix that the tests below recall.
const STUDIO_A: Mix = Mix { levels: [23; 16], pans: [60; 16] };

/// A yes is for the recorder and the song that the question was asked about.
#[test]
fn a_recall_is_not_made_on_a_recorder_that_came_after_the_question() {
    let _ = std::fs::remove_dir_all(folder("recall-other"));
    let fake = Fake::online();
    let files = MixFiles::at(folder("recall-other").join("mixes"));
    files.save("Studio A", &STUDIO_A, 16).unwrap();
    let mut w = session_page("recall-other", &fake);
    ask_recall(&mut w, "Studio A");
    // The recorder went away, and one with another device ID answers now.
    fake.change(|s| {
        s.epoch += 1;
        s.device = 3;
    });
    w.run();
    assert!(!shown(&w, "Recall \"Studio A\"?"));
    assert!(shown(&w, "The recorder or its song changed. Nothing was recalled."));
    assert_eq!(fake.take(), []);
    assert_eq!(files.names(), Ok(vec!["Studio A".to_owned()]));
    std::fs::remove_dir_all(folder("recall-other")).unwrap();
}

/// What the window shows can be old: a fader moved on the recorder without
/// telling, or a change still on its way. The mix kept is the one read after the yes.
#[test]
fn a_recall_reads_the_mix_from_now_first_and_keeps_what_was_read() {
    let _ = std::fs::remove_dir_all(folder("recall-read"));
    let fake = Fake::online();
    let files = MixFiles::at(folder("recall-read").join("mixes"));
    files.save("Studio A", &STUDIO_A, 16).unwrap();
    fake.change(|s| s.strips[1][Param::Level] = Value::Sent(9));
    let mut w = session_page("recall-read", &fake);
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    assert_eq!(files.names(), Ok(vec!["Studio A".to_owned()]), "nothing is kept before the read");
    fake.change(|s| {
        s.strips[0][Param::Level] = Value::Reported(71);
        s.strips[1][Param::Level] = Value::Reported(100);
        s.reading = false;
    });
    w.run();
    assert_eq!(fake.take(), [Command::RecallMix { mix: STUDIO_A, confirmed: true }]);
    let kept = files.load("Before recall 1", 16).unwrap();
    assert_eq!((&kept.levels[..3], kept.pans[0]), (&[71, 100, 60][..], 64));
    assert!(shown(&w, "The mix from before is saved as \"Before recall 1\"."));

    // A read that leaves a value in doubt keeps nothing and sends nothing.
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    fake.change(|s| {
        s.strips[4][Param::Pan] = Value::Sent(64);
        s.reading = false;
    });
    w.run();
    assert_eq!(fake.take(), []);
    assert!(shown(&w, "The recorder did not report all levels and pans. Nothing was recalled."));

    // Nor does a read during which the recorder or its song changed.
    fake.change(|s| s.strips[4][Param::Pan] = Value::Reported(64));
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    fake.change(|s| {
        s.epoch += 1;
        s.reading = false;
    });
    w.run();
    assert_eq!(fake.take(), []);
    assert!(shown(&w, "The recorder or its song changed. Nothing was recalled."));

    // Nor a recall whose page was left during the read: it would come at an unknown time.
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    w.key_press(Key::Num1);
    w.run();
    fake.change(|s| s.reading = false);
    w.run();
    w.key_press(Key::Num7);
    w.run();
    assert_eq!(
        fake.take(),
        [Command::ReadSetup, Command::ReadSong],
        "only what the page reads when it opens"
    );
    assert!(shown(&w, "The page was left before the mix from now was read. Nothing was recalled."));
    assert_eq!(files.names().unwrap().len(), 2);
    std::fs::remove_dir_all(folder("recall-read")).unwrap();
}

/// The result told beside what this page did is the result of that change.
#[test]
fn a_result_from_elsewhere_is_not_told_as_the_one_of_this_page() {
    let _ = std::fs::remove_dir_all(folder("recall-elsewhere"));
    let fake = Fake::online();
    MixFiles::at(folder("recall-elsewhere").join("mixes")).save("Studio A", &STUDIO_A, 16).unwrap();
    let mut w = session_page("recall-elsewhere", &fake);
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    fake.change(|s| s.reading = false);
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer, Command::RecallMix { mix: STUDIO_A, confirmed: true }]);
    let kept = "The mix from before is saved as \"Before recall 1\".";
    let own = "Mix of levels and pans: the recorder has something else.";
    // The fake gives every command the number 0.
    fake.change(|s| s.task = Some(Task { number: 0, kind: TaskKind::Mix, status: TaskStatus::Different }));
    w.run();
    assert!(shown(&w, kept) && shown(&w, own));
    // Another program recalls a mix after that, and the recorder confirms it.
    fake.change(|s| s.task = Some(Task { number: 4, kind: TaskKind::Mix, status: TaskStatus::Confirmed }));
    w.run();
    assert!(!shown(&w, "Mix of levels and pans: confirmed by the recorder."));
    assert!(shown(&w, "Mix of levels and pans, sent from elsewhere: confirmed by the recorder."));
    assert!(shown(&w, kept) && shown(&w, own), "this page's own result stays");
    std::fs::remove_dir_all(folder("recall-elsewhere")).unwrap();
}

/// The read is one command among others on their way. Until it was taken up,
/// the mixer that is shown is still the one from before.
#[test]
fn a_recall_waits_until_its_read_was_taken_up() {
    let _ = std::fs::remove_dir_all(folder("recall-queued"));
    let fake = Fake::online();
    let files = MixFiles::at(folder("recall-queued").join("mixes"));
    files.save("Studio A", &STUDIO_A, 16).unwrap();
    let mut w = session_page("recall-queued", &fake);
    ask_recall(&mut w, "Studio A");
    fake.number(5);
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    // Four commands are done, and the read has not begun.
    fake.change(|s| (s.commands, s.reading) = (4, false));
    w.run();
    assert_eq!(fake.take(), []);
    assert_eq!(files.names(), Ok(vec!["Studio A".to_owned()]));
    fake.change(|s| s.commands = 5);
    w.run();
    assert_eq!(fake.take(), [Command::RecallMix { mix: STUDIO_A, confirmed: true }]);
    std::fs::remove_dir_all(folder("recall-queued")).unwrap();
}

/// A result that the recorder gave before this page's change is not the
/// result of that change.
#[test]
fn a_result_from_before_is_not_told_as_the_one_of_a_new_change() {
    let _ = std::fs::remove_dir_all(folder("recall-older"));
    let fake = Fake::online();
    MixFiles::at(folder("recall-older").join("mixes")).save("Studio A", &STUDIO_A, 16).unwrap();
    let older = "Mix of levels and pans: confirmed by the recorder.";
    fake.change(|s| s.task = Some(Task { number: 3, kind: TaskKind::Mix, status: TaskStatus::Confirmed }));
    let mut w = session_page("recall-older", &fake);
    assert!(shown(&w, older), "until this page changes something");
    ask_recall(&mut w, "Studio A");
    fake.number(7);
    w.get_by_label("Recall").click();
    w.run();
    fake.change(|s| (s.commands, s.reading) = (7, false));
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer, Command::RecallMix { mix: STUDIO_A, confirmed: true }]);
    assert!(shown(&w, "The mix from before is saved as \"Before recall 1\"."));
    assert!(!shown(&w, older));
    assert!(!shown(&w, "sent from elsewhere"));
    fake.change(|s| s.task = Some(Task { number: 7, kind: TaskKind::Mix, status: TaskStatus::Running }));
    w.run();
    assert!(shown(&w, "Mix of levels and pans: waiting for the recorder."));
    std::fs::remove_dir_all(folder("recall-older")).unwrap();
}

/// When the mix from now cannot be kept, the recorder gets nothing.
#[test]
fn a_recall_is_not_sent_when_the_mix_from_before_cannot_be_kept() {
    let _ = std::fs::remove_dir_all(folder("recall-unkept"));
    let fake = Fake::online();
    let mixes = folder("recall-unkept").join("mixes");
    MixFiles::at(mixes.clone()).save("Studio A", &STUDIO_A, 16).unwrap();
    let mut w = session_page("recall-unkept", &fake);
    ask_recall(&mut w, "Studio A");
    w.get_by_label("Recall").click();
    w.run();
    assert_eq!(fake.take(), [Command::ReadMixer]);
    // The folder of the mixes is no folder any more.
    std::fs::remove_dir_all(&mixes).unwrap();
    std::fs::write(&mixes, b"").unwrap();
    fake.change(|s| s.reading = false);
    w.run();
    assert_eq!(fake.take(), []);
    assert!(!shown(&w, "The mix from before is saved"));
    std::fs::remove_dir_all(folder("recall-unkept")).unwrap();
}

/// A mix of another recorder, or a file that is none, is told and not used.
#[test]
fn a_mix_file_that_is_no_mix_of_this_recorder_is_not_recalled() {
    let _ = std::fs::remove_dir_all(folder("foreign"));
    let fake = Fake::online();
    let files = MixFiles::at(folder("foreign").join("mixes"));
    files.save("Other desk", &Mix { levels: [90; 16], pans: [64; 16] }, 3).unwrap();
    std::fs::write(files.folder().join("Broken.syx"), b"no mix").unwrap();
    let mut w = session_page("foreign", &fake);
    for (name, why) in [("Other desk", "Device ID 4"), ("Broken", "bytes")] {
        w.get_by_label("Recall mix...").click();
        w.run();
        w.get_by_label(name).click();
        w.run();
        assert!(!shown(&w, &format!("Recall \"{name}\"?")), "{name}");
        w.get_by_label_contains(why);
    }
    assert_eq!(fake.take(), []);
    std::fs::remove_dir_all(folder("foreign")).unwrap();
}

#[test]
fn the_guide_for_a_new_song_counts_the_songs_before_and_now() {
    let fake = Fake::online();
    fake.change(|s| s.songs = Some(4));
    let mut w = session_page("none", &fake);
    assert!(!shown(&w, "Songs before: 4"));
    w.get_by_label("New song...").click();
    w.step();
    // The read that the guide starts forgets the count. The one from before is the one shown then.
    fake.change(|s| s.songs = None);
    w.run();
    assert_eq!(fake.take(), [Command::ReadSong]);
    for label in [
        "On the recorder: SHIFT + F1 (SONG), then F2 (NEW).",
        "Name and create the song there. Then press Read song here.",
        "Songs before: 4",
    ] {
        assert!(shown(&w, label), "{label}");
    }
    assert!(shown(&w, "Songs before: 4") && shown(&w, "Songs on the disk: --"));
    fake.change(|s| s.songs = Some(4));
    w.run();
    assert!(!shown(&w, "The count went up. Check the title before you record."));
    fake.change(|s| s.songs = Some(5));
    w.run();
    assert!(shown(&w, "Songs before: 4") && shown(&w, "Songs on the disk: 5"));
    assert!(shown(&w, "The count went up. Check the title before you record."));
    w.get_by_label("New song...").click();
    w.run();
    assert!(!shown(&w, "Songs before: 4"), "the same button puts the guide away");
    assert_eq!(fake.take(), []);

    // Asked for before the recorder said how many songs it has.
    fake.change(|s| s.songs = None);
    w.get_by_label("New song...").click();
    w.run();
    assert!(shown(&w, "Songs before: --"));
    fake.change(|s| s.songs = Some(5));
    w.run();
    assert!(shown(&w, "Songs before: 5"));
    assert!(!shown(&w, "The count went up. Check the title before you record."));
}

#[test]
fn the_result_of_a_change_is_told_on_the_session_page() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    let mut tell = |kind: TaskKind, status: TaskStatus, text: &str| {
        fake.change(|s| s.task = Some(Task { number: 3, kind, status }));
        w.run();
        assert!(shown(&w, text), "{text}");
    };
    tell(TaskKind::Sync(SyncGen::Mtc), TaskStatus::Running, "Sync generator MTC: waiting for the recorder.");
    tell(
        TaskKind::Sync(SyncGen::Clock),
        TaskStatus::Confirmed,
        "Sync generator MIDI clock: confirmed by the recorder.",
    );
    tell(
        TaskKind::Rename("Take 2".into()),
        TaskStatus::Different,
        "Title \"Take 2\": the recorder has something else.",
    );
    tell(TaskKind::Mix, TaskStatus::NotSent, "Mix of levels and pans: not sent. Nothing was changed.");
    tell(
        TaskKind::Mix,
        TaskStatus::Unanswered,
        "Mix of levels and pans: no answer. It may be changed or not.",
    );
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
        for (name, value) in
            [("eq_on", 1), ("low_gain", 80), ("mid_gain", 40), ("mid_q", 64), ("high_gain", 64)]
                .into_iter()
                .chain([("fx1_switch", 2), ("fx1_level", 90), ("aux_switch", 1), ("aux_level", 45)])
                .chain([("insert2_mode", 1), ("insert2_send", 7), ("insert2_return", 5), ("fader_group", 3)])
        {
            s.strips[0][name.parse().unwrap()] = Value::Reported(value);
        }
        s.strips[0]["fx2_level".parse().unwrap()] = Value::Sent(70);
    });
    let hands = Fake::online();
    hands.change(|s| {
        (s.surface.open, s.ports.surface) = (true, Some("MIDI Mix MIDI 1".into()));
        s.ports.inputs = vec!["MIDI Mix MIDI 1".into()];
        for (i, at) in s.surface.at.iter_mut().enumerate() {
            let level = [20, 127, 60, 66, 0, 50, 90, 60][i];
            *at = [Some(10 * i as u8), Some(127), Some([64, 1, 127, 40, 64, 90, 70, 64][i]), Some(level)];
        }
    });
    let still = Fake::online();
    still.change(|s| {
        for i in 0..16_u8 {
            s.strips[usize::from(i)][Param::Route(i)] = Value::Reported(1);
            s.strips[16 + usize::from(i % 10)][Param::Route(i)] = Value::Reported(1);
            s.strips[usize::from(i)][Param::Take] = Value::Reported([0, 0, 2, 0, 5][usize::from(i % 5)]);
        }
        s.strips[3][Param::Route(9)] = Value::Sent(1);
        s.strips[9][Param::Take] = Value::Sent(3);
    });
    let mastering = Fake::online();
    mastering.change(|s| {
        run(s, Unit::Fx1, 35);
        s.effects[0].values[3] = Value::Sent(20);
        s.effects[1] = vs_engine::EffectState { silent: true, ..Default::default() };
    });
    let delays = Fake::online();
    delays.change(|s| run(s, Unit::Fx1, 18));
    let linked = Fake::online();
    linked.change(|s| {
        s.strips[0][Param::Link] = Value::Reported(1);
        s.strips[1][Param::Link] = Value::Reported(1);
        s.eq_mode = Value::Reported(0);
    });
    let unknown = Fake::online();
    unknown.change(|s| s.strips = Default::default());
    let tune = Fake::online();
    tune.change(|s| {
        s.ports.outputs = vec!["D-20 MIDI 1".into(), "UM-ONE MIDI 2".into()];
        s.ports.inputs = vec!["KeyStep MIDI 1".into()];
    });
    let mut events = Vec::new();
    for bar in 0..24_u32 {
        for (channel, keys, every, length) in
            [(0_u8, [48, 55, 52, 55], 24, 20), (1, [60, 64, 67, 72], 12, 10), (9, [36, 42, 38, 42], 6, 3)]
        {
            if channel == 1 && bar % 8 >= 6 || channel == 9 && bar < 4 {
                continue;
            }
            for step in 0..96 / every {
                let (tick, key) = (bar * 96 + step * every, keys[(step as usize + bar as usize) % 4]);
                events.push((tick, 0x90 | channel, key, 70 + (step * 13 % 50) as u8));
                events.push((tick + length, 0x80 | channel, key, 0));
            }
        }
    }
    events.sort_by_key(|event| event.0);
    open(&tune, 24, &events);
    tune.send(Command::Synth { channel: 1, port: Some("D-20 MIDI 1".into()) }).unwrap();
    tune.send(Command::Synth { channel: 9, port: Some("Juno-60".into()) }).unwrap();
    tune.send(Command::Song(SongCommand::Locate { tick: 2 * 96 + 30 })).unwrap();
    let silent = Fake::online();
    silent.change(|s| {
        s.link = Link::Silent;
        s.notice = "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, \
                    check Device ID, and check both MIDI cables."
            .into();
    });
    let known = Fake::online();
    known.change(|s| {
        s.identity = Some(Identity { device: 16, maker: 0x41, family: [0x0E, 0x01], version: [0, 0, 1, 0] });
        s.device_known = true;
        s.songs = Some(7);
        settings(s, [16, 0, 1, 1, 1, 2, 1]);
        s.task = Some(Task { number: 4, kind: TaskKind::Sync(SyncGen::Mtc), status: TaskStatus::Confirmed });
    });
    for (name, fake, width, scale, key) in [
        ("busy-1x", &busy, 1600.0, 1.0, None),
        ("busy-2x", &busy, 1600.0, 2.0, None),
        ("narrow", &busy, 900.0, 1.0, None),
        ("hands", &hands, 1600.0, 1.0, None),
        ("hands-session", &hands, 1600.0, 1.0, Some(Key::Num7)),
        ("wide", &busy, 2560.0, 1.0, None),
        ("record", &busy, 1600.0, 1.0, Some(Key::R)),
        ("routing", &still, 1600.0, 1.0, Some(Key::Num2)),
        ("routing-narrow", &still, 900.0, 1.0, Some(Key::Num2)),
        ("takes", &still, 1600.0, 1.0, Some(Key::Num3)),
        ("audio", &still, 1600.0, 1.0, Some(Key::Num5)),
        ("audio-narrow", &still, 1000.0, 1.0, Some(Key::Num5)),
        ("arrange", &tune, 1600.0, 1.0, Some(Key::Num6)),
        ("arrange-narrow", &tune, 1000.0, 1.0, Some(Key::Num6)),
        ("arrange-wide", &tune, 2560.0, 1.0, Some(Key::Num6)),
        ("effects", &still, 1600.0, 1.0, Some(Key::Num4)),
        ("effects-narrow", &delays, 900.0, 1.0, Some(Key::Num4)),
        ("effects-mastering", &mastering, 1600.0, 1.0, Some(Key::Num4)),
        ("linked", &linked, 1600.0, 1.0, Some(Key::ArrowRight)),
        ("unknown", &unknown, 1600.0, 1.0, None),
        ("silent", &silent, 1600.0, 1.0, None),
        ("session", &known, 1600.0, 1.0, Some(Key::Num7)),
        ("session-narrow", &known, 1000.0, 1.0, Some(Key::Num7)),
        ("session-wide", &known, 2560.0, 1.0, Some(Key::Num7)),
        ("session-new", &still, 1600.0, 1.0, Some(Key::Num7)),
    ] {
        let mut w = window(fake, width, scale);
        if let Some(key) = key {
            w.key_press(key);
            w.run_steps(if key == Key::Num5 { 30 } else { 4 });
        }
        if name.starts_with("arrange") {
            for key in [Key::ArrowDown, Key::ArrowRight, Key::ArrowRight, Key::Enter] {
                w.key_press(key);
                w.run_steps(2);
            }
            let note = w.query_all_by_label_contains(" at 3.2.").next().unwrap().rect().center();
            click_at(&mut w, note);
            w.run();
        }
        if name.starts_with("session") {
            for button in ["Rename...", "New song..."] {
                w.get_by_label(button).click();
                w.run();
            }
        }
        if name == "session-wide" {
            // Fire has no direction: that action is not offered.
            w.get_by_label("Preset Mixer").click();
            w.run();
            w.get_by_label("Input Fire: Play / Stop").click();
            w.run();
        }
        if name == "session-new" {
            w.get_by_label("Store locator 3").click();
            w.run();
        }
        if name.starts_with("audio") {
            let wave = w.get_by_label("Waveform").rect();
            drag_to(&mut w, wave.left_center() + vec2(250.0, 0.0), wave.left_center() + vec2(500.0, 0.0));
            let to = w.get_by_label("To handle").rect().center();
            drag_to(&mut w, to, to + vec2(380.0, 0.0));
        }
        w.render().unwrap().save(folder.join(format!("{name}.png"))).unwrap();
    }
}

/// A window with a gamepad plugged in, whose inputs do the actions with these
/// numbers, and the file that stands for the device.
fn pad_window(test: &str, fake: &Fake, map: [u8; 5]) -> (Harness<'static, Console>, File) {
    let folder = folder(test);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let [up, down, left, right, fire] = map;
    fs::write(folder.join("joymap.cfg"), format!("[1,{up},{down},{left},{right},{fire}]\r\n")).unwrap();
    let pad = File::create(folder.join("pad")).unwrap();
    (window_in(test, fake, 1600.0, 1.0), pad)
}

/// What the kernel gives for a gamepad: a time, a value, a kind and a number.
fn pad_event(kind: u8, number: u8, value: i16) -> [u8; 8] {
    let value = value.to_ne_bytes();
    [0, 0, 0, 0, value[0], value[1], kind, number]
}

/// The stick pushed all the way and let go, or the first button.
fn pad_press(pad: &mut File, input: Input) {
    let (kind, number, value) = match input {
        Input::Up => (2, 1, -32_767),
        Input::Down => (2, 1, 32_767),
        Input::Left => (2, 0, -32_767),
        Input::Right => (2, 0, 32_767),
        Input::Fire => (1, 0, 1),
    };
    for value in [value, 0] {
        pad.write_all(&pad_event(kind, number, value)).unwrap();
    }
}

fn push(w: &mut Harness<'_, Console>, pad: &mut File, input: Input) {
    pad_press(pad, input);
    w.run();
}

/// Whether the lamp of a button is on.
fn lit(w: &Harness<'_, Console>, label: &str) -> bool {
    w.get_by_label(label).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

/// The key and the gamepad do the same, and it is something.
fn same_as_key(w: &mut Harness<'_, Console>, pad: &mut File, fake: &Fake, input: Input, key: Key) {
    w.key_press(key);
    w.run();
    let by_key = fake.take();
    assert!(!by_key.is_empty(), "{key:?} does something here");
    push(w, pad, input);
    assert_eq!(fake.take(), by_key, "{input:?} as {key:?}");
}

#[test]
fn the_gamepad_does_what_the_keys_of_the_transport_do() {
    let fake = Fake::online();
    // Play, Stop, Rewind, Fast forward, and Play / Stop.
    let (mut w, mut pad) = pad_window("pad-transport", &fake, [9, 10, 11, 12, 8]);
    for (input, key) in
        [(Input::Up, Key::P), (Input::Left, Key::W), (Input::Right, Key::F), (Input::Fire, Key::Space)]
    {
        same_as_key(&mut w, &mut pad, &fake, input, key);
    }
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    fake.change(|s| s.motion = Motion::Playing);
    w.run();
    same_as_key(&mut w, &mut pad, &fake, Input::Down, Key::S);
    same_as_key(&mut w, &mut pad, &fake, Input::Fire, Key::Space);
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Stop)], "stops what runs");
    // Also a song that plays by itself, as on the Atari. The key starts the recorder then.
    fake.change(|s| (s.motion, s.session.playback) = (Motion::Stopped, Playback::Playing));
    w.run();
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Stop)]);
    w.key_press(Key::Space);
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    fake.change(|s| (s.session.playback, s.record) = (Playback::Stopped, Record::Pressed));
    w.run();
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Stop)], "and a recording");
    fake.change(|s| (s.motion, s.record) = (Motion::Playing, Record::Off));
    w.run();
    // Two at the same time are both done, Fire first as on the Atari.
    pad_press(&mut pad, Input::Right);
    pad_press(&mut pad, Input::Fire);
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Stop), transport(Mmc::Forward)]);
    fs::remove_dir_all(folder("pad-transport")).unwrap();

    // Zero, Punch out, Record, nothing, and locator 8.
    let fake = Fake::online();
    let (mut w, mut pad) = pad_window("pad-record", &fake, [13, 15, 14, 0, 23]);
    same_as_key(&mut w, &mut pad, &fake, Input::Up, Key::Z);
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), [], "an input that is off");
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Recall(7))]);
    fake.change(|s| (s.motion, s.record) = (Motion::Playing, Record::Pressed));
    w.run();
    same_as_key(&mut w, &mut pad, &fake, Input::Down, Key::O);

    // Record asks, as its key does, and nothing else is done meanwhile.
    fake.change(|s| {
        (s.motion, s.record) = (Motion::Stopped, Record::default());
        s.tracks_checked = true;
        s.strips[2][Param::Status] = Value::Reported(2);
    });
    w.run();
    push(&mut w, &mut pad, Input::Left);
    assert!(shown(&w, "Record on track 3?"));
    for input in [Input::Up, Input::Fire, Input::Left] {
        pad_press(&mut pad, input);
        w.run_steps(3);
    }
    assert_eq!(fake.take(), [], "nothing before the answer");
    w.get_by_label("Start recording").click();
    w.run();
    assert_eq!(fake.take(), [Command::Record { tracks: 0b100 }]);
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), [transport(Mmc::LocateZero)], "and after it again");
    fs::remove_dir_all(folder("pad-record")).unwrap();
}

#[test]
fn the_gamepad_trims_the_selected_strip_and_chooses_another() {
    let fake = Fake::online();
    let pan = |strip, value| Command::Set { strip, param: Param::Pan, value };
    // Fader +1, Fader -1, Pan left, Pan right, Next strip.
    let (mut w, mut pad) = pad_window("pad-mixer", &fake, [2, 3, 4, 5, 7]);
    let t1 = Strip::Track(0);
    for (input, wanted) in [
        (Input::Up, level(t1, 61)),
        (Input::Up, level(t1, 62)),
        (Input::Down, level(t1, 61)),
        (Input::Left, pan(t1, 63)),
        (Input::Right, pan(t1, 64)),
    ] {
        push(&mut w, &mut pad, input);
        assert_eq!(fake.take(), [wanted], "{input:?}");
    }
    // Two that come together add up.
    pad_press(&mut pad, Input::Up);
    pad_press(&mut pad, Input::Down);
    w.run();
    assert_eq!(fake.take(), [level(t1, 62), level(t1, 61)]);
    pad_press(&mut pad, Input::Left);
    pad_press(&mut pad, Input::Right);
    w.run();
    assert_eq!(fake.take(), [pan(t1, 63), pan(t1, 64)]);
    push(&mut w, &mut pad, Input::Fire);
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [], "choosing a strip sends nothing");
    assert!(shown(&w, "Track 3 low gain"));
    push(&mut w, &mut pad, Input::Down);
    assert_eq!(fake.take(), [level(T3, 59)]);
    // No further than the fader and the pan go, and not from a value nobody knows.
    fake.change(|s| {
        s.strips[2][Param::Level] = Value::Reported(127);
        s.strips[2][Param::Pan] = Value::Reported(1);
    });
    w.run();
    push(&mut w, &mut pad, Input::Up);
    push(&mut w, &mut pad, Input::Left);
    assert_eq!(fake.take(), []);
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), [pan(T3, 2)]);
    fake.change(|s| {
        s.strips[2][Param::Level] = Value::Reported(0);
        s.strips[2][Param::Pan] = Value::Reported(127);
    });
    w.run();
    push(&mut w, &mut pad, Input::Down);
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), []);
    fake.change(|s| s.strips[2][Param::Level] = Value::Unknown);
    w.run();
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), []);
    fs::remove_dir_all(folder("pad-mixer")).unwrap();

    // Previous strip, and the trims work on the other pages too.
    let fake = Fake::online();
    let (mut w, mut pad) = pad_window("pad-strips", &fake, [2, 0, 6, 7, 0]);
    for input in [Input::Right, Input::Right, Input::Right, Input::Left] {
        push(&mut w, &mut pad, input);
    }
    assert!(shown(&w, "Track 3 low gain"));
    press(&mut w, &[Key::Num2]);
    fake.take();
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), [level(T3, 61)]);
    fs::remove_dir_all(folder("pad-strips")).unwrap();
}

/// The Studio preset, which a gamepad has until another map is saved.
#[test]
fn the_directions_of_the_gamepad_follow_the_page() {
    let fake = Fake::online();
    open(&fake, 4, &[(0, 0x90, 60, 100), (24, 0x80, 60, 0), (96, 0x92, 64, 90), (108, 0x82, 64, 0)]);
    fake.take();
    let (mut w, mut pad) = pad_window("pad-page", &fake, [1, 1, 1, 1, 8]);
    fs::remove_file(folder("pad-page").join("joymap.cfg")).unwrap();
    // On the mixer, left and right choose the strip, up and down move its fader.
    push(&mut w, &mut pad, Input::Right);
    push(&mut w, &mut pad, Input::Right);
    assert!(shown(&w, "Track 3 low gain"));
    assert_eq!(fake.take(), []);
    push(&mut w, &mut pad, Input::Up);
    push(&mut w, &mut pad, Input::Up);
    push(&mut w, &mut pad, Input::Down);
    assert_eq!(fake.take(), [level(T3, 61), level(T3, 62), level(T3, 61)]);
    push(&mut w, &mut pad, Input::Left);
    assert!(shown(&w, "Track 2 low gain"));
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    // Both at once: the strip is chosen first and its fader moved, as on the Atari.
    pad_press(&mut pad, Input::Up);
    pad_press(&mut pad, Input::Right);
    w.run();
    assert!(shown(&w, "Track 3 low gain"));
    assert_eq!(fake.take(), [level(T3, 62)]);
    // A knob that has the keyboard is moved by the arrow keys and not by the gamepad.
    let low = "Track 3 low gain";
    w.get_by_label(low).focus();
    w.run();
    w.key_press(Key::ArrowUp);
    w.run();
    assert_eq!(fake.take().len(), 1, "the knob by the key");
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), [level(T3, 63)], "the fader by the gamepad");
    // On the effects, left and right choose the unit, and up and down are nothing.
    press(&mut w, &[Key::Num4]);
    fake.take();
    let names = &Algorithm::all()[0].fields;
    let at = names.iter().position(|f| f.name == "EQ: Low EQ Frequency").unwrap();
    fake.change(|s| s.effects[0].values[at] = Value::Reported(1));
    w.run();
    w.get_by_label("FX1 EQ: Low EQ Frequency").focus();
    w.run();
    w.key_press(Key::ArrowUp);
    w.run();
    assert_eq!(fake.take().len(), 1, "the knob by the key");
    for input in [Input::Up, Input::Down] {
        push(&mut w, &mut pad, input);
    }
    assert_eq!(fake.take(), [], "and not by the gamepad");
    assert!(!shown(&w, "FX3 master insert"));
    push(&mut w, &mut pad, Input::Right);
    push(&mut w, &mut pad, Input::Right);
    assert!(shown(&w, "FX3 master insert"));
    push(&mut w, &mut pad, Input::Left);
    assert!(!shown(&w, "FX3 master insert"));
    assert_eq!(fake.take(), []);
    // In the song the directions are nothing: the Atari has them on its mixer only.
    press(&mut w, &[Key::Num6]);
    assert!(shown(&w, "C4 at 1.1.00, 24 ticks, velocity 100"));
    for input in [Input::Down, Input::Down, Input::Right, Input::Up, Input::Left] {
        push(&mut w, &mut pad, input);
    }
    assert!(shown(&w, "C4 at 1.1.00, 24 ticks, velocity 100"));
    assert!(wishes(&fake).is_empty() && fake.take().is_empty());
    fs::remove_dir_all(folder("pad-page")).unwrap();
}

#[test]
fn what_is_no_input_of_the_gamepad_does_nothing() {
    let fake = Fake::online();
    // Fader +1 on Up, which no key stands for.
    let (mut w, mut pad) = pad_window("pad-other", &fake, [2, 10, 11, 12, 8]);
    // Buttons after the first two, other axes, and a stick that is moved less than half.
    for event in [
        pad_event(1, 2, 1),
        pad_event(1, 2, 0),
        pad_event(1, 9, 1),
        pad_event(2, 2, 32_767),
        pad_event(2, 5, -32_767),
        pad_event(2, 0, 16_000),
        pad_event(2, 0, 0),
        pad_event(3, 0, 1),
    ] {
        pad.write_all(&event).unwrap();
        w.run();
    }
    assert_eq!(fake.take(), []);
    // While a field has the keyboard, the gamepad does nothing, as the keys.
    press(&mut w, &[Key::Num2]);
    fake.take();
    w.get_by_label("Name").focus();
    w.run();
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), []);
    w.key_press(Key::Escape);
    w.run();
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), [transport(Mmc::Forward)], "and after it again");
    fs::remove_dir_all(folder("pad-other")).unwrap();
}

#[test]
fn the_map_of_the_gamepad_is_made_and_saved_on_the_session_page() {
    let fake = Fake::online();
    let (mut w, mut pad) = pad_window("pad-map", &fake, [9, 10, 11, 12, 8]);
    let file = folder("pad-map").join("joymap.cfg");
    press(&mut w, &[Key::Num7]);
    fake.take();
    assert!(shown(&w, "pad") && !shown(&w, "No gamepad found"));
    assert!(lit(&w, "Preset Transport") && !lit(&w, "Preset Studio"));
    assert!(lit(&w, "Input Up: Play") && shown(&w, "Up does") && lit(&w, "Action Play"));
    // A press here chooses its input and does nothing else.
    push(&mut w, &mut pad, Input::Fire);
    assert!(lit(&w, "Input Fire: Play / Stop") && !lit(&w, "Input Up: Play"));
    assert!(shown(&w, "Fire does") && lit(&w, "Action Play / Stop") && !lit(&w, "Action Play"));
    push(&mut w, &mut pad, Input::Left);
    assert!(lit(&w, "Input Left: Rewind"));
    // Not while a question is open.
    w.get_by_label("Recall mix...").click();
    w.run();
    push(&mut w, &mut pad, Input::Fire);
    w.key_press(Key::Escape);
    w.run();
    assert!(lit(&w, "Input Left: Rewind") && !lit(&w, "Input Fire: Play / Stop"));
    assert_eq!(fake.take(), []);
    // Fire has no direction, so it is not offered that.
    w.get_by_label("Input Fire: Play / Stop").click();
    w.run();
    assert!(w.get_by_label("Action Page direction").accesskit_node().is_disabled());
    w.get_by_label("Action Locator 8").click();
    w.run();
    assert!(lit(&w, "Input Fire: Locator 8") && shown(&w, "Assignment active. Save to keep it."));
    assert!(!lit(&w, "Preset Transport"), "no preset any more");
    w.get_by_label("Input Down: Stop").click();
    w.run();
    assert!(!w.get_by_label("Action Page direction").accesskit_node().is_disabled());
    w.get_by_label("Action Page direction").click();
    w.run();
    assert!(lit(&w, "Input Down: Page direction"));
    assert_eq!(fs::read(&file).unwrap(), b"[1,9,10,11,12,8]\r\n", "nothing is saved before Save");
    w.get_by_label("Save map").click();
    w.run();
    assert!(shown(&w, "Saved."));
    assert_eq!(fs::read(&file).unwrap(), b"[1,9,1,11,12,23]\r\n");
    assert_eq!(fs::read(file.with_extension("bak")).unwrap(), b"[1,9,10,11,12,8]\r\n");
    // It is used at once.
    press(&mut w, &[Key::Num1]);
    push(&mut w, &mut pad, Input::Fire);
    assert_eq!(fake.take(), [transport(Mmc::Recall(7))]);

    // A preset is the whole map.
    press(&mut w, &[Key::Num7]);
    fake.take();
    w.get_by_label("Preset Locators").click();
    w.run();
    assert!(lit(&w, "Preset Locators") && shown(&w, "Preset active. Save to keep it."));
    for label in ["Up: Locator 1", "Down: Locator 2", "Left: Locator 3", "Right: Locator 4", "Fire: Stop"] {
        assert!(shown(&w, &format!("Input {label}")), "{label}");
    }
    // A save that fails is told, and the map stays in use.
    fs::remove_dir_all(folder("pad-map")).unwrap();
    fs::write(folder("pad-map"), "").unwrap();
    w.get_by_label("Save map").click();
    w.run();
    assert!(!shown(&w, "Saved.") && w.query_by_label_contains("vs-window-").is_some());
    assert!(lit(&w, "Preset Locators"));
    fs::remove_file(folder("pad-map")).unwrap();
}

#[test]
fn a_map_file_that_is_gone_or_no_map_is_told() {
    let fake = Fake::online();
    // Without a file there is nothing to tell.
    let (mut w, _pad) = pad_window("pad-file", &fake, [2, 3, 4, 5, 8]);
    let file = folder("pad-file").join("joymap.cfg");
    press(&mut w, &[Key::Num7]);
    assert!(lit(&w, "Preset Mixer") && !shown(&w, "Saved."));
    assert!(w.query_by_label_contains("map file").is_none());
    drop(w);
    // Only the file kept at the last save is there.
    fs::rename(&file, file.with_extension("bak")).unwrap();
    let mut w = window_in("pad-file", &fake, 1600.0, 1.0);
    press(&mut w, &[Key::Num7]);
    assert!(shown(&w, "The map file was gone. The one kept at the last save is used."));
    assert!(lit(&w, "Preset Mixer"));
    drop(w);
    // A file that is no map is not replaced by the older one, as on the Atari.
    fs::write(&file, "[1,2,3,4,5,1]").unwrap();
    let mut w = window_in("pad-file", &fake, 1600.0, 1.0);
    press(&mut w, &[Key::Num7]);
    assert!(shown(&w, "The map file cannot be read. The Studio preset is used."));
    assert!(lit(&w, "Preset Studio"));
    fs::remove_dir_all(folder("pad-file")).unwrap();
}

#[test]
fn a_gamepad_that_is_unplugged_is_shown_and_used_again_when_it_is_back() {
    let fake = Fake::online();
    let (mut w, mut pad) = pad_window("pad-back", &fake, [9, 10, 11, 12, 8]);
    let device = folder("pad-back").join("pad");
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    press(&mut w, &[Key::Num7]);
    fake.take();
    assert!(shown(&w, "pad"));
    fs::remove_file(&device).unwrap();
    w.run_steps(2);
    assert!(shown(&w, "No gamepad found") && !shown(&w, "pad"));
    let mut pad = File::create(&device).unwrap();
    w.run_steps(2);
    assert!(shown(&w, "pad") && !shown(&w, "No gamepad found"));
    press(&mut w, &[Key::Num1]);
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), [transport(Mmc::Forward)]);
    fs::remove_dir_all(folder("pad-back")).unwrap();
}

/// The gamepad may be playing a game while this window is open.
#[test]
fn the_gamepad_counts_only_while_the_window_has_the_focus() {
    let fake = Fake::online();
    // Play, Fader -1, Rewind, Fast forward, Locator 1.
    let (mut w, mut pad) = pad_window("pad-focus", &fake, [9, 3, 11, 12, 16]);
    push(&mut w, &mut pad, Input::Up);
    assert_eq!(fake.take(), [transport(Mmc::Play)]);
    w.input_mut().focused = false;
    w.run();
    for input in Input::ALL {
        push(&mut w, &mut pad, input);
    }
    assert_eq!(fake.take(), [], "another window has the focus");
    // What was pressed meanwhile is not done when the focus is back.
    pad_press(&mut pad, Input::Fire);
    pad_press(&mut pad, Input::Down);
    w.input_mut().focused = true;
    w.run();
    assert_eq!(fake.take(), []);
    push(&mut w, &mut pad, Input::Right);
    assert_eq!(fake.take(), [transport(Mmc::Forward)]);
    // Of two that come together one waits a frame. It is not done once the focus went.
    pad_press(&mut pad, Input::Up);
    pad_press(&mut pad, Input::Right);
    w.step();
    w.input_mut().focused = false;
    w.run();
    w.input_mut().focused = true;
    w.run();
    assert_eq!(fake.take(), [transport(Mmc::Forward)]);
    // Nor is an input chosen on the session page.
    press(&mut w, &[Key::Num7]);
    fake.take();
    w.input_mut().focused = false;
    w.run();
    push(&mut w, &mut pad, Input::Fire);
    assert!(lit(&w, "Input Up: Play") && !lit(&w, "Input Fire: Locator 1"));
    fs::remove_dir_all(folder("pad-focus")).unwrap();
}

/// A window without a gamepad says so and still makes maps.
#[test]
fn without_a_gamepad_the_session_page_says_so() {
    let fake = Fake::online();
    let mut w = session_page("none", &fake);
    assert!(shown(&w, "No gamepad found") && lit(&w, "Preset Studio"));
    w.get_by_label("Preset Mixer").click();
    w.run();
    assert!(lit(&w, "Preset Mixer") && lit(&w, "Input Up: Fader +1"));
    assert_eq!(fake.take(), []);
}
