//! A gamepad as the Atari's joystick: four directions and Fire.
//!
//! It is read from the kernel's joystick device, `/dev/input/js0` and so on,
//! whose events are 8 bytes each: a time, a value, a kind and a number.

use crate::{
    theme,
    widgets::{self, Lit},
};
use egui::{Align2, RichText, Sense, Ui, vec2};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};
use vs_link::JoyFile;
use vs_proto::{Action, Input, JoyLoad, JoyMap};

const O_NONBLOCK: i32 = 0o4000;
const EVENT: usize = 8;
const BUTTON: u8 = 1;
const AXIS: u8 = 2;
/// On what the device reports when it is opened: how things stand, which is no press.
const INIT: u8 = 0x80;
/// A stick counts from half of its way, and until it is back at a quarter:
/// one that trembles at the half is pressed once.
const HALF: i16 = 16_384;
const LET_GO: i16 = 8_192;
/// While the window sleeps, a gamepad that is not there is looked for this often.
const LOOK: Duration = Duration::from_millis(500);
/// A device that came is tried this often: it may not be ready at once. One
/// that is no gamepad, or may not be read, is left alone after that.
const TRIES: u32 = 6;
/// The kernel's numbers for the left stick and the hat.
const ABS_X: u32 = 0;
const ABS_HAT0X: u32 = 0x10;
/// And for the buttons of joysticks and gamepads, of which the lowest is the device's first button.
const BUTTONS: std::ops::Range<u32> = 0x120..0x140;
/// A key to write with and the left button of a mouse, which no gamepad has.
const KEY_A: u32 = 30;
const BTN_LEFT: u32 = 0x110;

/// Whether the kernel's list of a device's keys, as in `capabilities/key`, is
/// that of a gamepad or a joystick: it has a button of one, and neither a key
/// to write with nor a mouse button. Some keyboards and mice come as joystick
/// devices too, and what those send must move no fader. The list is in words
/// of `width` bits, the highest first.
pub fn is_gamepad(text: &str, width: u32) -> bool {
    let words: Vec<_> = text.split_whitespace().rev().map(|word| u64::from_str_radix(word, 16)).collect();
    let has = |code: u32| {
        let word = words.get((code / width) as usize);
        matches!(word, Some(Ok(bits)) if bits >> (code % width) & 1 == 1)
    };
    BUTTONS.into_iter().any(has) && !has(KEY_A) && !has(BTN_LEFT)
}
/// The order in which the Atari takes inputs that come together, so that a
/// strip is chosen before its fader is moved.
const ORDER: [Input; 5] = [Input::Fire, Input::Left, Input::Right, Input::Up, Input::Down];

/// Which of the device's axes are the left stick and the hat, across and down each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Axes {
    pub stick: Option<(u8, u8)>,
    pub hat: Option<(u8, u8)>,
}

impl Default for Axes {
    /// A stick is the first two axes wherever there is one.
    fn default() -> Self {
        Self { stick: Some((0, 1)), hat: None }
    }
}

impl Axes {
    /// From the kernel's list of the axes a device has, as in
    /// `capabilities/abs`: the joystick device numbers them in that order.
    pub fn from_abs(text: &str) -> Self {
        // The last word holds the low numbers, where the stick and the hat are.
        let low = text.split_whitespace().next_back().map(|word| u64::from_str_radix(word, 16));
        let Some(Ok(bits)) = low else { return Self::default() };
        let place =
            |code: u32| (bits >> code & 1 == 1).then(|| (bits & ((1 << code) - 1)).count_ones() as u8);
        let pair = |code: u32| place(code).zip(place(code + 1));
        Self { stick: pair(ABS_X), hat: pair(ABS_HAT0X) }
    }
}

/// The first two buttons are Fire. Which one the first is, is the gamepad's
/// choice: on a pad with A and B that was tried, B is the first and A the second.
const FIRE: usize = 2;

/// A device that is open.
struct Open {
    path: PathBuf,
    name: String,
    file: File,
    axes: Axes,
    /// Bytes of an event that has not come whole.
    rest: Vec<u8>,
    stick: [i16; 2],
    hat: [i16; 2],
    /// What is held, in the order of `Input::ALL`.
    held: [bool; 5],
    /// Which of up, down, left and right the stick or the hat is at.
    at: [bool; 4],
    /// Up and down, or left and right, came while the other pair was held.
    /// They count for nothing until they are let go.
    second: [bool; 2],
    /// Which of the two buttons that are Fire is down.
    fire: [bool; FIRE],
}

impl Open {
    /// What is held after an axis moved. A direction that is held stays so
    /// until its axis is most of the way back.
    ///
    /// One direction counts at a time. A real d-pad gave "up" by itself for
    /// parts of a second while only "left" was pressed (HARDWARE.md,
    /// 2026-12-19), and such an "up" would move a fader.
    fn settle(&mut self) {
        let ways = [(1, -1), (1, 1), (0, -1), (0, 1)];
        let before = self.at;
        for (at, (i, sign)) in self.at.iter_mut().zip(ways) {
            let far = [self.stick[i], self.hat[i]].iter().map(|v| v.saturating_mul(sign)).max();
            *at = far >= Some(HALF) || *at && far >= Some(LET_GO);
        }
        // Up and down are the pair 0, left and right the pair 1.
        let pair = |at: [bool; 4], pair: usize| at[2 * pair] || at[2 * pair + 1];
        for this in 0..2 {
            let other = 1 - this;
            if !pair(self.at, this) {
                self.second[this] = false;
            } else if !pair(before, this) && pair(self.at, other) && !self.second[other] {
                self.second[this] = true;
            }
        }
        for way in 0..4 {
            self.held[way] = self.at[way] && !self.second[way / 2];
        }
    }

    /// Takes one event and tells which inputs went down with it.
    fn take(&mut self, event: [u8; EVENT]) -> [bool; 5] {
        let before = self.held;
        let value = i16::from_ne_bytes([event[4], event[5]]);
        let (kind, number) = (event[6], event[7]);
        let axis = |pair: Option<(u8, u8)>| match pair {
            Some((across, _)) if across == number => Some(0),
            Some((_, down)) if down == number => Some(1),
            _ => None,
        };
        match kind & !INIT {
            BUTTON if usize::from(number) < FIRE => {
                self.fire[usize::from(number)] = value != 0;
                self.held[Input::Fire as usize] = self.fire.contains(&true);
            }
            AXIS => {
                if let Some(i) = axis(self.axes.stick) {
                    self.stick[i] = value;
                }
                if let Some(i) = axis(self.axes.hat) {
                    self.hat[i] = value;
                }
                self.settle();
            }
            _ => {}
        }
        let after = self.held;
        let pressed = kind & INIT == 0;
        std::array::from_fn(|i| pressed && after[i] && !before[i])
    }
}

/// Where the gamepad is looked for.
enum Place {
    /// Among the joystick devices of the system: the folder they are in, and
    /// the folder in which the kernel tells about them.
    Any(PathBuf, PathBuf),
    /// A device given by its path.
    At(PathBuf, Axes),
}

impl Default for Place {
    fn default() -> Self {
        Self::Any("/dev/input".into(), "/sys/class/input".into())
    }
}

/// The gamepad, wherever it is plugged in.
#[derive(Default)]
pub struct Pad {
    place: Place,
    open: Option<Open>,
    /// Wakes the window when the device has something.
    wake: Option<egui::Context>,
    /// Whether a device is open, for the thread that looks for one.
    have: Arc<AtomicBool>,
    /// Whether what the device sends is wanted now, for the thread that waits for it.
    listening: Arc<AtomicBool>,
}

fn open(path: &Path, axes: impl FnOnce() -> (Axes, String)) -> Option<Open> {
    let file = OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(path).ok()?;
    let (axes, name) = axes();
    Some(Open {
        path: path.into(),
        name,
        file,
        axes,
        rest: Vec::new(),
        stick: [0; 2],
        hat: [0; 2],
        held: [false; 5],
        at: [false; 4],
        second: [false; 2],
        fire: [false; FIRE],
    })
}

impl Pad {
    /// A device at this path, which may come and go.
    pub fn at(path: PathBuf, axes: Axes) -> Self {
        Self { place: Place::At(path, axes), ..Self::default() }
    }

    /// Where the device can be.
    fn places(&self) -> Vec<PathBuf> {
        match &self.place {
            Place::At(path, _) => vec![path.clone()],
            Place::Any(devices, _) => (0..8).map(|n| devices.join(format!("js{n}"))).collect(),
        }
    }

    /// Lets the window be drawn when the gamepad has something or is plugged
    /// in, also while nothing else happens. The window is drawn only when
    /// something asks for it.
    pub fn wake(&mut self, ctx: &egui::Context) {
        self.wake = Some(ctx.clone());
        let (ctx, places, have) = (ctx.clone(), self.places(), Arc::downgrade(&self.have));
        let _ = thread::Builder::new().name("vs-gamepad-look".into()).spawn(move || {
            let (mut seen, mut was_open, mut tries) = (vec![false; places.len()], false, 0);
            loop {
                thread::sleep(LOOK);
                // Until there is no gamepad to look for any more.
                let Some(have) = have.upgrade() else { return };
                let open = have.load(Ordering::Relaxed);
                // One that was unplugged may be back before this looked.
                if was_open && !open {
                    seen.fill(false);
                }
                was_open = open;
                let there: Vec<bool> = places.iter().map(|place| place.exists()).collect();
                if there.iter().zip(&seen).any(|(now, before)| *now && !before) {
                    tries = TRIES;
                }
                seen = there;
                if !open && tries > 0 {
                    tries -= 1;
                    ctx.request_repaint();
                }
            }
        });
    }

    /// Says whether the window wants what the gamepad sends. While it does
    /// not, the gamepad wakes nobody: it may be playing a game.
    pub fn listen(&self, on: bool) {
        self.listening.store(on, Ordering::Relaxed);
    }

    /// The name of the device that is open.
    pub fn name(&self) -> Option<&str> {
        self.open.as_ref().map(|open| open.name.as_str())
    }

    fn find(&self) -> Option<Open> {
        let (devices, about) = match &self.place {
            Place::At(path, axes) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                return open(path, || (*axes, name));
            }
            Place::Any(devices, about) => (devices, about),
        };
        (0..8).find_map(|n| {
            let about = about.join(format!("js{n}/device"));
            let text = |file: &str| fs::read_to_string(about.join(file)).ok();
            // The kernel writes these lists in words as long as this program's.
            if !text("capabilities/key").is_some_and(|keys| is_gamepad(&keys, usize::BITS)) {
                return None;
            }
            open(&devices.join(format!("js{n}")), || {
                let axes = text("capabilities/abs").map_or_else(Axes::default, |abs| Axes::from_abs(&abs));
                let name = text("name").map(|name| name.trim().to_owned()).filter(|name| !name.is_empty());
                (axes, name.unwrap_or_else(|| format!("Joystick {}", n + 1)))
            })
        })
    }

    /// A reader of its own that waits for the device. Every reader of a
    /// joystick device gets every event.
    fn watch(&self, path: &Path) {
        let Some(ctx) = self.wake.clone() else { return };
        let (path, listening) = (path.to_owned(), self.listening.clone());
        let _ = thread::Builder::new().name("vs-gamepad".into()).spawn(move || {
            let Ok(mut file) = File::open(path) else { return };
            let mut event = [0; EVENT];
            loop {
                match file.read(&mut event) {
                    Ok(1..) if listening.load(Ordering::Relaxed) => ctx.request_repaint(),
                    Ok(1..) => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
            // Gone: the window shows that.
            ctx.request_repaint();
        });
    }

    /// The inputs that went down since the last call, each once, in the
    /// Atari's order.
    pub fn poll(&mut self) -> Vec<Input> {
        // A device that was unplugged takes its path with it.
        if self.open.as_ref().is_some_and(|open| !open.path.exists()) {
            self.open = None;
        }
        if self.open.is_none() {
            self.open = self.find();
            if let Some(open) = &self.open {
                self.watch(&open.path);
            }
        }
        let pressed = self.read();
        self.have.store(self.open.is_some(), Ordering::Relaxed);
        pressed
    }

    fn read(&mut self) -> Vec<Input> {
        let Some(open) = &mut self.open else { return Vec::new() };
        let mut pressed = [false; 5];
        let mut buffer = [0; EVENT * 32];
        loop {
            match open.file.read(&mut buffer) {
                // Nothing more for now.
                Ok(0) => break,
                Ok(count) => open.rest.extend_from_slice(&buffer[..count]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    // Unplugged. It is looked for again.
                    self.open = None;
                    return Vec::new();
                }
            }
        }
        let whole = open.rest.len() / EVENT * EVENT;
        let events: Vec<u8> = open.rest.drain(..whole).collect();
        for event in events.as_chunks::<EVENT>().0 {
            let went = open.take(*event);
            pressed.iter_mut().zip(went).for_each(|(pressed, went)| *pressed |= went);
        }
        ORDER.into_iter().filter(|input| pressed[*input as usize]).collect()
    }
}

/// The gamepad with what its inputs do.
pub struct Gamepad {
    pad: Pad,
    file: Result<JoyFile, String>,
    pub map: JoyMap,
    /// Presses that wait for their turn: the transport takes one in a frame.
    waiting: VecDeque<Input>,
    /// Whether the window had the focus when the gamepad was read last.
    listened: bool,
    /// The input whose action is chosen on the session page.
    pub selected: Input,
    /// How loading or saving the map ended. False when it went wrong.
    told: Option<(bool, String)>,
}

impl Default for Gamepad {
    fn default() -> Self {
        Self::new(Pad::default(), JoyFile::open())
    }
}

impl Gamepad {
    pub fn new(pad: Pad, file: Result<JoyFile, String>) -> Self {
        let (map, found) = file.as_ref().map_or((JoyMap::STUDIO, JoyLoad::Preset), JoyFile::load);
        let told = match found {
            JoyLoad::Own | JoyLoad::Preset => None,
            JoyLoad::Recovered => {
                Some((true, "The map file was gone. The one kept at the last save is used.".into()))
            }
            JoyLoad::Unreadable => {
                Some((false, "The map file cannot be read. The Studio preset is used.".into()))
            }
        };
        Self { pad, file, map, waiting: VecDeque::new(), listened: false, selected: Input::Up, told }
    }

    pub fn wake(&mut self, ctx: &egui::Context) {
        self.pad.wake(ctx);
    }

    /// Reads what the gamepad has. A press counts only while the window has
    /// the focus, as a key does: the gamepad may be playing a game meanwhile.
    /// What was pressed before the focus came is not done afterwards.
    pub fn poll(&mut self, focused: bool) {
        self.pad.listen(focused);
        let pressed = self.pad.poll();
        if focused && self.listened {
            self.waiting.extend(pressed);
        } else {
            self.waiting.clear();
        }
        self.listened = focused;
    }

    /// The oldest press that nothing was done with yet.
    pub fn take(&mut self) -> Option<Input> {
        self.waiting.pop_front()
    }

    pub fn is_waiting(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// The block on the session page: presets, the five inputs, the actions and Save.
    pub fn ui(&mut self, ui: &mut Ui, width: f32) {
        widgets::group(ui, "GAMEPAD", width, 0.0, |ui| {
            let found = self.pad.name().map(str::to_owned);
            let (ink, text) = match &found {
                Some(name) => (theme::TEXT, name.as_str()),
                None => (theme::FAINT, "No gamepad found"),
            };
            ui.label(RichText::new(text).color(ink));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let size = vec2(((width - 9.0) / 4.0).floor(), 22.0);
                for (name, preset) in JoyMap::PRESETS {
                    let lit = Lit::Shown(self.map == preset);
                    let label = format!("Preset {name}");
                    if widgets::lamp(ui, size, name, &label, lit, theme::LCD).clicked() {
                        self.map = preset;
                        self.told = Some((true, "Preset active. Save to keep it.".into()));
                    }
                }
            });
            ui.add_space(2.0);
            for input in Input::ALL {
                ui.horizontal(|ui| {
                    let action = self.map.get(input).name();
                    let label = format!("Input {}: {action}", input.name());
                    let lit = Lit::Shown(self.selected == input);
                    if widgets::lamp(ui, vec2(58.0, 20.0), input.name(), &label, lit, theme::SOLO).clicked() {
                        self.selected = input;
                    }
                    let (rect, _) = ui.allocate_exact_size(vec2(150.0, 20.0), Sense::hover());
                    ui.painter().text(
                        rect.left_center(),
                        Align2::LEFT_CENTER,
                        action,
                        theme::text(12.0),
                        theme::TEXT,
                    );
                });
            }
            ui.add_space(4.0);
            let heading = format!("{} does", self.selected.name());
            ui.label(RichText::new(heading).color(theme::DIM).font(theme::text(12.0)));
            let actions: Vec<_> = Action::all().collect();
            let size = vec2(((width - 3.0) / 2.0).floor(), 19.0);
            ui.spacing_mut().item_spacing = vec2(3.0, 2.0);
            for pair in actions.chunks(2) {
                ui.horizontal(|ui| {
                    for action in pair {
                        let mut tried = self.map;
                        // What no map can hold is not offered.
                        let lit = if tried.set(self.selected, *action) {
                            Lit::Shown(self.map.get(self.selected) == *action)
                        } else {
                            Lit::Unknown
                        };
                        let (name, label) = (action.name(), format!("Action {}", action.name()));
                        if widgets::lamp(ui, size, &name, &label, lit, theme::PLAY).clicked() {
                            self.map = tried;
                            self.told = Some((true, "Assignment active. Save to keep it.".into()));
                        }
                    }
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                if ui.button("Save map").clicked() {
                    let saved =
                        self.file.as_ref().map_err(Clone::clone).and_then(|file| file.save(&self.map));
                    self.told = Some(match saved {
                        Ok(()) => (true, "Saved.".into()),
                        Err(why) => (false, why),
                    });
                }
                if let Some((good, text)) = &self.told {
                    ui.label(RichText::new(text).color(if *good { theme::PLAY } else { theme::RECORD }));
                }
            });
            let hint = "On this page a press on the gamepad chooses its input and does nothing else.";
            ui.label(RichText::new(hint).color(theme::DIM).font(theme::text(12.0)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn event(kind: u8, number: u8, value: i16) -> [u8; 8] {
        let value = value.to_ne_bytes();
        [0, 0, 0, 0, value[0], value[1], kind, number]
    }

    /// A file that stands for the device, and the gamepad that reads it.
    fn device(test: &str, axes: Axes) -> (PathBuf, File, Pad) {
        let path = std::env::temp_dir().join(format!("vs-pad-{}-{test}", std::process::id()));
        let file = File::create(&path).unwrap();
        (path.clone(), file, Pad::at(path, axes))
    }

    const BOTH: Axes = Axes { stick: Some((0, 1)), hat: Some((6, 7)) };

    #[test]
    fn the_kernels_list_of_axes_tells_where_stick_and_hat_are() {
        // Two sticks, two triggers and a hat, as most gamepads have them.
        assert_eq!(Axes::from_abs("3003f\n"), BOTH);
        // A stick with a throttle and a hat.
        assert_eq!(Axes::from_abs("30043"), Axes { stick: Some((0, 1)), hat: Some((3, 4)) });
        // Only a hat. A kernel with words of 32 bits gives two, the low numbers last.
        assert_eq!(Axes::from_abs("30000"), Axes { stick: None, hat: Some((0, 1)) });
        assert_eq!(Axes::from_abs("3 30003"), Axes { stick: Some((0, 1)), hat: Some((2, 3)) });
        // One half of a stick is none.
        assert_eq!(Axes::from_abs("1"), Axes { stick: None, hat: None });
        for unknown in ["", "xyz", "3 x"] {
            assert_eq!(Axes::from_abs(unknown), Axes::default(), "{unknown:?}");
        }
    }

    /// The lists of the gamepad, the keyboard and the mouse are those of real
    /// devices, read from `/sys/class/input`.
    #[test]
    fn only_a_device_with_the_buttons_of_a_gamepad_is_one() {
        // A gamepad with two buttons, and a joystick with a trigger.
        assert!(is_gamepad("3000000000000 0 0 0 0\n", 64));
        assert!(is_gamepad("100000000 0 0 0 0", 64));
        assert!(is_gamepad("80000000 0 0 0 0 0 0 0 0 0", 32));
        assert!(is_gamepad("1 0 0 0 0 0 0 0 0 0", 32));
        // One with keys beside its buttons that are none to write with.
        assert!(is_gamepad("3000000000000 0 0 8000 20000000", 64));
        // A keyboard and a mouse, which have other buttons.
        let keyboard = "3f00733fff 0 0 483ffff17aff32d bfd4444600000000 1 130ff38b17d007 \
                        ffff7bfad941dfff ffbeffdfffefffff fffffffffffffffe";
        let mouse = "3f00733fff 0 0 483ffff17aff32d bfd4444600000000 ffff0001 130ff38b17d000 \
                     677bfad9415fed 19ed68000004400 10000002";
        assert!(!is_gamepad(keyboard, 64) && !is_gamepad(mouse, 64));
        // Nor is one that has the buttons of a gamepad with a key to write
        // with, or with the left button of a mouse.
        assert!(!is_gamepad("3000000000000 0 0 0 40000000", 64));
        assert!(!is_gamepad("3000000010000 0 0 0 0", 64));
        assert!(!is_gamepad("10000 0 0 0 0 0 0 0 0 40000000", 32));
        assert!(!is_gamepad("10000 10000 0 0 0 0 0 0 0 0", 32));
        // The buttons before and after those of gamepads, and lists that are none.
        assert!(!is_gamepad("fffeffff 0 0 0 0", 64) && !is_gamepad("1 0 0 0 0 0", 64));
        assert!(!is_gamepad("fffe0000 0 0 0 0 0 0 0 0", 32));
        for none in ["", "0", "8000 10000000000000 0", "x 0 0 0 0", "3000000000000"] {
            assert!(!is_gamepad(none, 64), "{none:?}");
        }
    }

    /// What a real "usb gamepad" sent on 2026-12-19 while its d-pad was pressed
    /// left, right, up and down, one after the other.
    #[test]
    fn a_d_pad_that_adds_up_to_left_by_itself_gives_one_direction_for_one_press() {
        let (path, mut file, mut pad) = device("d-pad", BOTH);
        assert_eq!(pad.poll(), []);
        let left = [(0, -32_767), (1, -32_767), (1, 0), (1, -32_767), (1, 0), (0, 0)];
        let rest = [(0, 32_767), (0, 0), (1, -32_767), (1, 0), (1, 32_767), (1, 0)];
        let mut press = |events: &[(u8, i16)]| {
            events.iter().for_each(|(axis, value)| file.write_all(&event(AXIS, *axis, *value)).unwrap());
            pad.poll()
        };
        assert_eq!(press(&left), [Input::Left]);
        assert_eq!(press(&rest[..2]), [Input::Right]);
        assert_eq!(press(&rest[2..4]), [Input::Up]);
        assert_eq!(press(&rest[4..]), [Input::Down]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn stick_hat_and_button_are_the_five_inputs() {
        let (path, mut file, mut pad) = device("inputs", BOTH);
        assert_eq!(pad.poll(), []);
        assert_eq!(pad.name(), Some(path.file_name().unwrap().to_str().unwrap()));
        let mut send = |events: &[[u8; 8]]| events.iter().for_each(|event| file.write_all(event).unwrap());
        // Half of the way counts, less does not.
        send(&[event(AXIS, 0, 16_383), event(AXIS, 1, -16_383)]);
        assert_eq!(pad.poll(), []);
        send(&[event(AXIS, 0, 16_384)]);
        assert_eq!(pad.poll(), [Input::Right]);
        // Held is no new press, and further out neither.
        send(&[event(AXIS, 0, 32_767)]);
        assert_eq!(pad.poll(), []);
        // A stick that trembles at the half is held until it is a quarter of the way back.
        send(&[
            event(AXIS, 0, 16_383),
            event(AXIS, 0, 16_384),
            event(AXIS, 0, 8_192),
            event(AXIS, 0, 20_000),
        ]);
        assert_eq!(pad.poll(), []);
        send(&[event(AXIS, 0, 8_191), event(AXIS, 0, 16_383)]);
        assert_eq!(pad.poll(), [], "let go, and not far enough again");
        send(&[event(AXIS, 0, 16_384)]);
        assert_eq!(pad.poll(), [Input::Right]);
        send(&[
            event(AXIS, 0, 0),
            event(AXIS, 1, -32_768),
            event(AXIS, 1, -8_192),
            event(AXIS, 1, -8_191),
            event(AXIS, 1, -16_384),
        ]);
        assert_eq!(pad.poll(), [Input::Up], "the same the other way");
        send(&[event(AXIS, 1, 0), event(AXIS, 1, -16_384)]);
        assert_eq!(pad.poll(), [Input::Up]);
        send(&[event(AXIS, 1, 0)]);
        // One direction at a time: what comes while another is held counts
        // for nothing, also after the first is let go, until it is let go too.
        send(&[event(AXIS, 0, 0), event(AXIS, 0, -32_767), event(AXIS, 1, -32_767)]);
        assert_eq!(pad.poll(), [Input::Left]);
        send(&[event(AXIS, 1, 0), event(AXIS, 1, -32_767), event(AXIS, 1, 32_767)]);
        assert_eq!(pad.poll(), [], "the d-pad of 2026-12-19 gave up twice while left was held");
        send(&[event(AXIS, 0, 0)]);
        assert_eq!(pad.poll(), [], "down is held since before left was let go");
        send(&[event(AXIS, 0, 32_767)]);
        assert_eq!(pad.poll(), [Input::Right], "the other way is free meanwhile");
        send(&[event(AXIS, 0, 0), event(AXIS, 1, 0), event(AXIS, 1, 32_767)]);
        assert_eq!(pad.poll(), [Input::Down], "let go and pressed again");
        send(&[event(AXIS, 0, -32_767)]);
        assert_eq!(pad.poll(), [], "and now left is the one that came second");
        send(&[event(AXIS, 0, 0), event(AXIS, 1, 0)]);
        // The hat gives the same, and with the stick held it is no second press.
        send(&[event(AXIS, 7, -32_767), event(AXIS, 1, -32_767)]);
        assert_eq!(pad.poll(), [Input::Up]);
        send(&[event(AXIS, 7, 0)]);
        assert_eq!(pad.poll(), [], "the stick still holds it");
        send(&[event(AXIS, 1, 0), event(AXIS, 6, 32_767), event(AXIS, 6, 0), event(AXIS, 6, -32_767)]);
        assert_eq!(pad.poll(), [Input::Left, Input::Right], "each once, in the Atari's order");
        // Only the first two buttons are Fire, and other axes are nothing.
        send(&[event(BUTTON, 2, 1), event(BUTTON, 9, 1), event(AXIS, 2, 32_767), event(AXIS, 5, -32_767)]);
        assert_eq!(pad.poll(), []);
        // The second one is Fire as the first: A and B of a pad that has both.
        send(&[event(BUTTON, 1, 1)]);
        assert_eq!(pad.poll(), [Input::Fire]);
        send(&[event(BUTTON, 0, 1), event(BUTTON, 1, 0)]);
        assert_eq!(pad.poll(), [], "Fire was held all the while");
        send(&[event(BUTTON, 1, 1)]);
        assert_eq!(pad.poll(), [], "and the other one with it is no second press");
        send(&[event(BUTTON, 0, 0), event(BUTTON, 1, 0), event(BUTTON, 1, 1), event(BUTTON, 1, 0)]);
        assert_eq!(pad.poll(), [Input::Fire]);
        send(&[event(BUTTON, 0, 1), event(AXIS, 6, 0), event(AXIS, 1, 32_767)]);
        assert_eq!(pad.poll(), [Input::Fire, Input::Down], "Fire goes with any direction");
        send(&[event(BUTTON, 0, 0), event(BUTTON, 0, 1), event(BUTTON, 0, 0)]);
        assert_eq!(pad.poll(), [Input::Fire]);
        fs::remove_file(path).unwrap();
    }

    /// What the device tells when it is opened is how things stand.
    #[test]
    fn what_is_held_when_the_device_opens_is_no_press() {
        let (path, mut file, mut pad) = device("init", BOTH);
        for event in
            [event(BUTTON | INIT, 0, 1), event(AXIS | INIT, 1, -32_767), event(AXIS | INIT, 6, 32_767)]
        {
            file.write_all(&event).unwrap();
        }
        assert_eq!(pad.poll(), []);
        // And it is known to be held: let go and pressed again counts.
        file.write_all(&event(BUTTON, 0, 1)).unwrap();
        assert_eq!(pad.poll(), [], "it was down already");
        file.write_all(&event(BUTTON, 0, 0)).unwrap();
        file.write_all(&event(BUTTON, 0, 1)).unwrap();
        assert_eq!(pad.poll(), [Input::Fire]);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_event_that_comes_in_two_parts_is_one() {
        let (path, mut file, mut pad) = device("parts", Axes::default());
        let press = event(BUTTON, 0, 1);
        file.write_all(&press[..5]).unwrap();
        assert_eq!(pad.poll(), []);
        file.write_all(&press[5..]).unwrap();
        assert_eq!(pad.poll(), [Input::Fire]);
        // Without a hat in the device, its usual numbers are other axes.
        file.write_all(&event(AXIS, 7, -32_767)).unwrap();
        assert_eq!(pad.poll(), []);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_gamepad_that_went_away_is_found_again_when_it_is_back() {
        let (path, mut file, mut pad) = device("back", Axes::default());
        file.write_all(&event(BUTTON, 0, 1)).unwrap();
        assert_eq!(pad.poll(), [Input::Fire]);
        fs::remove_file(&path).unwrap();
        assert!(pad.poll().is_empty() && pad.name().is_none());
        // Back, and held as it was when it left: that is a new press on a new device.
        let mut file = File::create(&path).unwrap();
        file.write_all(&event(BUTTON, 0, 1)).unwrap();
        assert_eq!(pad.poll(), [Input::Fire]);
        assert!(pad.name().is_some());
        fs::remove_file(path).unwrap();
        // One that never was there costs nothing.
        let mut none = Pad::at(std::env::temp_dir().join("vs-pad-none"), Axes::default());
        assert!(none.poll().is_empty() && none.name().is_none());
    }

    /// The folders of a system with four joystick devices, of which the last
    /// is a gamepad. Each has the first button down and its hat to the left.
    fn system(test: &str) -> (PathBuf, Pad) {
        let root = std::env::temp_dir().join(format!("vs-pad-{}-{test}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (devices, about) = (root.join("dev"), root.join("sys"));
        fs::create_dir_all(&devices).unwrap();
        let gamepad = "3000000000000 0 0 0 0\n";
        let lists = [
            // A keyboard that has axes, one with the buttons of a gamepad, a mouse with them.
            ("Keys", "3f00733fff 0 0 483ffff17aff32d bfd4444600000000 1 130ff38b17d007 ffff7bfad941dfff\n"),
            ("Keys and buttons", "3000000000000 0 0 0 40000000\n"),
            ("Mouse and buttons", "3000000010000 0 0 0 0\n"),
            ("Test pad", gamepad),
        ];
        for (n, (name, keys)) in lists.into_iter().enumerate() {
            let folder = about.join(format!("js{n}/device"));
            fs::create_dir_all(folder.join("capabilities")).unwrap();
            fs::write(folder.join("name"), format!("{name}\n")).unwrap();
            fs::write(folder.join("capabilities/key"), keys).unwrap();
            fs::write(folder.join("capabilities/abs"), "3003f\n").unwrap();
            let sent = [event(BUTTON, 0, 1), event(AXIS, 6, -32_767)].concat();
            fs::write(devices.join(format!("js{n}")), sent).unwrap();
        }
        (root.clone(), Pad { place: Place::Any(devices, about), ..Pad::default() })
    }

    /// The devices are found as the kernel shows them.
    #[test]
    fn the_first_joystick_device_that_is_a_gamepad_is_the_one() {
        let (root, mut pad) = system("find");
        assert_eq!(pad.places().len(), 8);
        assert_eq!(pad.poll(), [Input::Fire, Input::Left], "with the hat where the kernel says it is");
        assert_eq!(pad.name(), Some("Test pad"));
        // Without a name it has a number, and without the list of its axes a stick.
        fs::remove_file(root.join("sys/js3/device/name")).unwrap();
        fs::remove_file(root.join("sys/js3/device/capabilities/abs")).unwrap();
        fs::remove_file(root.join("dev/js3")).unwrap();
        assert!(pad.poll().is_empty() && pad.name().is_none());
        fs::write(root.join("dev/js3"), event(AXIS, 0, -32_767)).unwrap();
        assert_eq!(pad.poll(), [Input::Left]);
        assert_eq!(pad.name(), Some("Joystick 4"));
        // One of which the kernel tells nothing is none.
        fs::remove_file(root.join("sys/js3/device/capabilities/key")).unwrap();
        fs::remove_file(root.join("dev/js3")).unwrap();
        assert!(pad.poll().is_empty());
        fs::write(root.join("dev/js3"), event(BUTTON, 0, 1)).unwrap();
        assert!(pad.poll().is_empty() && pad.name().is_none());
        // An earlier one that is a gamepad now is taken.
        fs::write(root.join("sys/js1/device/capabilities/key"), "100000000 0 0 0 0").unwrap();
        assert_eq!(pad.poll(), [Input::Fire, Input::Left]);
        assert_eq!(pad.name(), Some("Keys and buttons"));
        fs::remove_dir_all(root).unwrap();
    }

    /// What asks the window to be drawn, as a channel to wait on.
    fn woken() -> (egui::Context, std::sync::mpsc::Receiver<()>) {
        let (tell, told) = std::sync::mpsc::channel();
        let ctx = egui::Context::default();
        ctx.set_request_repaint_callback(move |_| _ = tell.send(()));
        sleep(&ctx, &told);
        (ctx, told)
    }

    /// Draws the window until nothing asks for it any more. From then on the
    /// next one who asks is told.
    fn sleep(ctx: &egui::Context, told: &std::sync::mpsc::Receiver<()>) {
        for _ in 0..3 {
            // The textures of a frame nobody shows are let go.
            ctx.run_ui(egui::RawInput::default(), |_| {}).textures_delta.clear();
        }
        while told.try_recv().is_ok() {}
    }

    const SOON: Duration = Duration::from_secs(5);

    /// The window sleeps until something asks for it, so a gamepad that is
    /// plugged in has to.
    #[test]
    fn a_sleeping_window_is_woken_for_a_gamepad_that_is_plugged_in() {
        let (path, file, mut pad) = device("look", Axes::default());
        fs::remove_file(&path).unwrap();
        let (ctx, told) = woken();
        pad.wake(&ctx);
        assert!(told.recv_timeout(LOOK * 2).is_err(), "nothing while there is none");
        drop(file);
        File::create(&path).unwrap();
        assert!(told.recv_timeout(SOON).is_ok());
        // Until it is open, the window is asked again: it may not be ready at once.
        sleep(&ctx, &told);
        assert!(told.recv_timeout(SOON).is_ok());
        // Once it is open, the window is left alone. A plain file ends at
        // once, which may be told once, as the end of a device is.
        assert!(pad.poll().is_empty() && pad.name().is_some());
        let alone = (0..3).any(|_| {
            sleep(&ctx, &told);
            told.recv_timeout(LOOK * 2).is_err()
        });
        assert!(alone);
        // Unplugged and back before anybody looked: it is found again.
        fs::remove_file(&path).unwrap();
        assert!(pad.poll().is_empty() && pad.name().is_none());
        sleep(&ctx, &told);
        File::create(&path).unwrap();
        assert!(told.recv_timeout(SOON).is_ok());
        assert!(pad.poll().is_empty() && pad.name().is_some());
        // And nobody looks for a gamepad that is no more.
        fs::remove_file(&path).unwrap();
        assert!(pad.poll().is_empty() && pad.name().is_none());
        drop(pad);
        File::create(&path).unwrap();
        assert!(told.recv_timeout(LOOK * 2).is_err());
        fs::remove_file(path).unwrap();
    }

    /// A joystick device that is no gamepad must not keep the window awake.
    #[test]
    fn a_device_that_is_no_gamepad_is_left_alone_after_a_while() {
        let (root, mut pad) = system("none");
        fs::remove_file(root.join("sys/js3/device/capabilities/key")).unwrap();
        let (ctx, told) = woken();
        pad.wake(&ctx);
        // It is tried a few times, as it may not be ready at once.
        for _ in 0..TRIES {
            assert!(told.recv_timeout(LOOK * 3).is_ok());
            assert!(pad.poll().is_empty() && pad.name().is_none());
            sleep(&ctx, &told);
        }
        assert!(told.recv_timeout(LOOK * 3).is_err(), "and then no more");
        // Another one that comes is tried again.
        fs::write(root.join("dev/js5"), []).unwrap();
        assert!(told.recv_timeout(SOON).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    /// A named pipe waits as a device does. Its two readers share what is
    /// sent, which those of a device do not, so the presses are not counted here.
    #[test]
    fn a_sleeping_window_is_woken_by_what_the_gamepad_sends() {
        let path = std::env::temp_dir().join(format!("vs-pad-{}-pipe", std::process::id()));
        let _ = fs::remove_file(&path);
        assert!(std::process::Command::new("mkfifo").arg(&path).status().unwrap().success());
        let (ctx, told) = woken();
        let folder = std::env::temp_dir().join(format!("vs-pad-{}-pipe-map", std::process::id()));
        let map = JoyFile::at(folder.join("joymap.cfg"));
        let mut pad = Gamepad::new(Pad::at(path.clone(), Axes::default()), Ok(map));
        pad.wake(&ctx);
        // The window has not the focus: the gamepad may be playing a game.
        pad.poll(false);
        assert!(pad.pad.name().is_some());
        let mut device = OpenOptions::new().write(true).open(&path).unwrap();
        sleep(&ctx, &told);
        device.write_all(&event(BUTTON, 0, 1)).unwrap();
        assert!(told.recv_timeout(LOOK).is_err(), "nobody listens");
        pad.poll(true);
        assert_eq!(pad.take(), None, "pressed before the focus came");
        for _ in 0..2 {
            sleep(&ctx, &told);
            device.write_all(&event(BUTTON, 0, 1)).unwrap();
            assert!(told.recv_timeout(SOON).is_ok(), "for what it sends, every time");
        }
        // And when it is unplugged, so that the window shows that, with the focus or without.
        pad.poll(false);
        sleep(&ctx, &told);
        drop(device);
        assert!(told.recv_timeout(SOON).is_ok(), "for its end");
        fs::remove_file(path).unwrap();
    }

    /// With a gamepad plugged in, this prints its name, where its stick and
    /// its hat are, and every press for `VS_PAD_SECONDS` seconds, 20 unless set:
    /// `cargo test -p vs-studio --lib -- --ignored a_real_gamepad --nocapture`
    #[test]
    #[ignore = "needs a gamepad"]
    fn a_real_gamepad_is_found_and_read() {
        let seconds = std::env::var("VS_PAD_SECONDS").ok().and_then(|text| text.parse().ok()).unwrap_or(20);
        let end = std::time::Instant::now() + Duration::from_secs(seconds);
        let mut pad = Pad::default();
        let mut found = false;
        while std::time::Instant::now() < end {
            let pressed = pad.poll();
            if let (false, Some(open)) = (found, &pad.open) {
                println!("found {}: {:?}", open.name, open.axes);
                found = true;
            }
            pressed.iter().for_each(|input| println!("{}", input.name()));
            thread::sleep(Duration::from_millis(5));
        }
        assert!(found, "no gamepad at /dev/input/js0 to js7");
    }
}
