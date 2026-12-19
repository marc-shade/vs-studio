//! The whole window, drawn from a recorder state.

use crate::{
    adjust::keys_are_free,
    arrange::Arrange,
    audio::Audio,
    detail,
    effects::Effects,
    gamepad::{Gamepad, Pad},
    mixer::{self, Mixer},
    routing::Routing,
    session::Session,
    takes, theme,
    transport::Transport,
    widgets::{self, Lit},
};
use egui::{CentralPanel, Event, Frame, Key, Margin, Modifiers, Panel, RichText, Ui, vec2};
use vs_engine::{Command, Link, Motion, Playback, State};
use vs_link::{Desk, JoyFile, MixFiles, RouteFiles, SongFiles};
use vs_proto::{Action, Input, Mmc, Param};

/// How long an error stays in front of the recorder's own messages.
const ERROR_TIME: f64 = 5.0;
/// Windows lower than this start without the settings of the selected strip.
const ROOM: f32 = 700.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    Mixer,
    Routing,
    Takes,
    Effects,
    Audio,
    Arrange,
    Session,
}

const PAGES: [(Page, &str, Key); 7] = [
    (Page::Mixer, "MIXER", Key::Num1),
    (Page::Routing, "ROUTING", Key::Num2),
    (Page::Takes, "V-TRACKS", Key::Num3),
    (Page::Effects, "EFFECTS", Key::Num4),
    (Page::Audio, "AUDIO", Key::Num5),
    (Page::Arrange, "ARRANGE", Key::Num6),
    (Page::Session, "SESSION", Key::Num7),
];

#[derive(Default)]
pub struct Console {
    page: Page,
    routing: Routing,
    effects: Effects,
    audio: Audio,
    arrange: Arrange,
    session: Session,
    gamepad: Gamepad,
    transport: Transport,
    mixer: Mixer,
    error: Option<(String, f64)>,
    /// Whether the settings of the selected strip are shown. Until someone
    /// decides, they are when there is room.
    detail: Option<bool>,
    /// Which set of values was shown last: see [`State::epoch`].
    epoch: u64,
}

impl Console {
    /// A fader held while the recorder went away or opened another song must
    /// not carry its old value over.
    fn let_go(&mut self, ui: &Ui, state: &State) {
        // The notes of a song are no values of the recorder. They stay in
        // the hand, and what is owed is done on the next page.
        if self.page == Page::Arrange {
            return;
        }
        if state.link != Link::Online || state.epoch != self.epoch {
            ui.ctx().stop_dragging();
            self.epoch = state.epoch;
        }
    }

    /// With routing files in another place than the user's data folder.
    pub fn with_files(files: RouteFiles) -> Self {
        Self { routing: Routing::new(Ok(files)), ..Self::default() }
    }

    /// With songs in another place too.
    #[must_use]
    pub fn with_songs(mut self, songs: SongFiles) -> Self {
        self.arrange = Arrange::new(Ok(songs));
        self
    }

    /// And mixes.
    #[must_use]
    pub fn with_mixes(mut self, mixes: MixFiles) -> Self {
        self.session = Session::new(Ok(mixes));
        self
    }

    /// And a gamepad at a path of its own, with its map in this file.
    #[must_use]
    pub fn with_gamepad(mut self, pad: Pad, map: JoyFile) -> Self {
        self.gamepad = Gamepad::new(pad, Ok(map));
        self
    }

    /// Lets the gamepad wake the window, which is drawn only when something happens.
    pub fn wake(&mut self, ctx: &egui::Context) {
        self.gamepad.wake(ctx);
    }

    /// One step of the selected strip's fader or pan, as on the Atari. Steps
    /// that come together add up.
    fn trim(&self, state: &State, param: Param, by: i16, commands: &mut Vec<Command>) {
        let strip = self.mixer.selected();
        let sent = commands.iter().rev().find_map(|command| match command {
            Command::Set { strip: s, param: p, value } if (*s, *p) == (strip, param) => Some(*value),
            _ => None,
        });
        let Some(now) = sent.or_else(|| state.strip(strip)[param].get()) else { return };
        let range = param.range();
        let value = (i16::from(now) + by).clamp((*range.start()).into(), (*range.end()).into()) as u8;
        if value != now {
            commands.push(Command::Set { strip, param, value });
        }
    }

    /// What the gamepad's inputs do. Where a transport key does the same, the
    /// key is pressed for it, so that both ask and are refused alike. No other
    /// key is pressed: a knob that has the keyboard is not the gamepad's.
    fn pad(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        self.gamepad.poll(ui.input(|i| i.focused));
        while let Some(input) = self.gamepad.take() {
            // As with a key, nothing while a field or a question has the keyboard.
            if !keys_are_free(ui.ctx()) {
                continue;
            }
            // On the page where the map is made, a press only chooses its input.
            if self.page == Page::Session {
                self.gamepad.selected = input;
                continue;
            }
            let key = match (self.gamepad.map.get(input), input) {
                (Action::Off, _) | (Action::PageDirection, Input::Fire) => None,
                // Left and right choose where the page has a row to choose
                // from, and on the mixer up and down move the fader of the
                // strip, which is chosen first as on the Atari.
                (Action::PageDirection, Input::Left | Input::Right) => {
                    let by = if input == Input::Left { -1 } else { 1 };
                    match self.page {
                        Page::Mixer => self.mixer.step(by),
                        Page::Effects => self.effects.step(by),
                        Page::Audio => self.audio.step(by),
                        Page::Routing | Page::Takes | Page::Arrange | Page::Session => {}
                    }
                    None
                }
                (Action::PageDirection, Input::Up | Input::Down) => {
                    if self.page == Page::Mixer {
                        self.trim(state, Param::Level, if input == Input::Up { 1 } else { -1 }, commands);
                    }
                    None
                }
                (Action::LevelUp, _) => {
                    self.trim(state, Param::Level, 1, commands);
                    None
                }
                (Action::LevelDown, _) => {
                    self.trim(state, Param::Level, -1, commands);
                    None
                }
                (Action::PanLeft, _) => {
                    self.trim(state, Param::Pan, -1, commands);
                    None
                }
                (Action::PanRight, _) => {
                    self.trim(state, Param::Pan, 1, commands);
                    None
                }
                (Action::PrevStrip, _) => {
                    self.mixer.step(-1);
                    None
                }
                (Action::NextStrip, _) => {
                    self.mixer.step(1);
                    None
                }
                // As on the Atari, Stop while the song goes, and here also
                // while the recorder does.
                (Action::TogglePlay, _) => {
                    let recorder = matches!(state.motion, Motion::Playing | Motion::Shuttling);
                    let song = state.session.playback != Playback::Stopped;
                    Some(if recorder || song || state.record.is_on() { Key::S } else { Key::P })
                }
                (Action::Play, _) => Some(Key::P),
                (Action::Stop, _) => Some(Key::S),
                (Action::Rewind, _) => Some(Key::W),
                (Action::Forward, _) => Some(Key::F),
                (Action::Zero, _) => Some(Key::Z),
                (Action::Record, _) => Some(Key::R),
                (Action::PunchOut, _) => Some(Key::O),
                (Action::Locator(slot), _) => {
                    commands.push(Command::Transport { action: Mmc::Recall(slot), confirmed: false });
                    None
                }
            };
            let Some(key) = key else { continue };
            ui.input_mut(|i| {
                for pressed in [true, false] {
                    let (physical_key, repeat, modifiers) = (None, false, Modifiers::NONE);
                    i.events.push(Event::Key { key, physical_key, pressed, repeat, modifiers });
                }
            });
            // The transport takes one key in a frame, so the next waits for the next frame.
            if self.gamepad.is_waiting() {
                ui.ctx().request_repaint();
            }
            break;
        }
    }

    fn shows_detail(&self, ui: &Ui) -> bool {
        self.page == Page::Mixer && self.detail.unwrap_or(ui.max_rect().height() >= ROOM)
    }

    /// Opening it leads back to the mixer, which it belongs to.
    fn show_detail(&mut self, open: bool) {
        self.detail = Some(open);
        if open {
            self.page = Page::Mixer;
        }
    }

    fn complain(&mut self, ui: &Ui, why: String) {
        self.error = Some((why, ui.input(|i| i.time) + ERROR_TIME));
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(ERROR_TIME));
    }

    /// False when the keyboard belongs to a field, a menu or a question.
    fn keys(&mut self, ui: &Ui) -> bool {
        if !keys_are_free(ui.ctx()) || self.transport.is_asking() {
            return false;
        }
        let pressed = |wanted: Key| {
            let is = |event: &Event| {
                matches!(event, Event::Key { key, pressed: true, repeat: false, modifiers, .. }
                    if *key == wanted && modifiers.is_none())
            };
            ui.input(|i| i.events.iter().any(is))
        };
        for (page, _, key) in PAGES {
            if pressed(key) {
                self.page = page;
            }
        }
        if pressed(Key::E) {
            self.show_detail(!self.shows_detail(ui));
        }
        let presses = |key| ui.input(|i| i.num_presses(key)) as isize;
        let by = presses(Key::ArrowRight) - presses(Key::ArrowLeft);
        match self.page {
            Page::Mixer => self.mixer.step(by),
            Page::Effects => self.effects.step(by),
            Page::Audio => self.audio.step(by),
            // The song's page reads the arrows itself, for its two parts.
            Page::Routing | Page::Takes | Page::Arrange | Page::Session => {}
        }
        true
    }

    pub fn ui(&mut self, ui: &mut Ui, desk: &dyn Desk) {
        let state = desk.state();
        let now = ui.input(|i| i.time);
        self.let_go(ui, &state);
        let mut commands = Vec::new();
        self.pad(ui, &state, &mut commands);
        if let Some(why) = self.routing.follow(&state) {
            self.complain(ui, why);
        }
        let free = self.keys(ui);
        let mut open = self.shows_detail(ui);
        let before = open;
        let frame = |margin| Frame::new().fill(theme::DESK).inner_margin(margin);
        Panel::top("transport").exact_size(76.0).frame(frame(Margin::symmetric(10, 8))).show(ui, |ui| {
            commands.extend(self.transport.ui(ui, &state, &mut open));
        });
        if open != before {
            self.show_detail(open);
        }
        Panel::bottom("notice").exact_size(32.0).frame(frame(Margin::symmetric(12, 4))).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                for (page, text, key) in PAGES {
                    let name = format!("{text} page ({})", key.symbol_or_name());
                    let lit = Lit::Shown(self.page == page);
                    if widgets::lamp(ui, vec2(78.0, 22.0), text, &name, lit, theme::LCD).clicked() {
                        self.page = page;
                    }
                }
                ui.add_space(10.0);
                match self.error.as_ref().filter(|(_, until)| now < *until) {
                    Some((text, _)) => ui.label(RichText::new(text).color(theme::RECORD)),
                    None => ui.label(RichText::new(&state.notice).color(theme::DIM)),
                };
            });
        });
        if open {
            Panel::bottom("strip").exact_size(detail::HEIGHT).frame(frame(Margin::symmetric(10, 4))).show(
                ui,
                |ui| {
                    ui.add_enabled_ui(state.link == Link::Online, |ui| {
                        let strip = self.mixer.selected();
                        commands.extend(detail::ui(ui, strip, &state));
                    });
                },
            );
        }
        if self.page != Page::Session {
            self.session.leave();
        }
        CentralPanel::default().frame(frame(Margin::symmetric(10, 4))).show(ui, |ui| {
            match self.page {
                Page::Mixer => commands.extend(self.mixer.ui(ui, &state)),
                Page::Routing => commands.extend(self.routing.ui(ui, &state, desk)),
                Page::Takes => commands.extend(takes::ui(ui, &state)),
                Page::Effects => {
                    commands.extend(self.effects.ui(ui, &state, state.link == Link::Online));
                }
                Page::Audio => commands.extend(self.audio.ui(ui, &state, state.link == Link::Online)),
                Page::Arrange => commands.extend(self.arrange.ui(ui, &state, free)),
                Page::Session => commands.extend(self.session.ui(ui, &state, desk, &mut self.gamepad)),
            }
            // A song is written and played without the recorder too.
            let needed = self.page != Page::Arrange;
            if needed && state.link != Link::Online && mixer::absent(ui, &state) {
                commands.push(Command::Identify);
            }
        });
        for command in commands {
            if let Err(error) = desk.send(command) {
                self.complain(ui, error.to_string());
            }
        }
    }
}
