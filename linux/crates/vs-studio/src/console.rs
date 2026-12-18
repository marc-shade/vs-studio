//! The whole window, drawn from a recorder state.

use crate::{
    adjust::keys_are_free,
    detail,
    mixer::{self, Mixer},
    theme,
    transport::Transport,
};
use egui::{CentralPanel, Event, Frame, Key, Margin, Panel, RichText, Ui};
use vs_engine::{Command, Link, State};
use vs_link::Desk;

/// How long an error stays in front of the recorder's own messages.
const ERROR_TIME: f64 = 5.0;
/// Windows lower than this start without the settings of the selected strip.
const ROOM: f32 = 700.0;

#[derive(Default)]
pub struct Console {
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
        if state.link != Link::Online || state.epoch != self.epoch {
            ui.ctx().stop_dragging();
            self.epoch = state.epoch;
        }
    }

    fn shows_detail(&self, ui: &Ui) -> bool {
        self.detail.unwrap_or(ui.max_rect().height() >= ROOM)
    }

    pub fn ui(&mut self, ui: &mut Ui, desk: &dyn Desk) {
        let state = desk.state();
        let now = ui.input(|i| i.time);
        self.let_go(ui, &state);
        let mut commands = Vec::new();
        if keys_are_free(ui.ctx()) && !self.transport.is_asking() {
            let presses = |key| ui.input(|i| i.num_presses(key)) as isize;
            self.mixer.step(presses(Key::ArrowRight) - presses(Key::ArrowLeft));
            let pressed = |event: &Event| {
                let Event::Key { key: Key::E, pressed: true, repeat: false, modifiers, .. } = event else {
                    return false;
                };
                modifiers.is_none()
            };
            if ui.input(|i| i.events.iter().any(pressed)) {
                self.detail = Some(!self.shows_detail(ui));
            }
        }
        let mut open = self.shows_detail(ui);
        let before = open;
        let frame = |margin| Frame::new().fill(theme::DESK).inner_margin(margin);
        Panel::top("transport").exact_size(76.0).frame(frame(Margin::symmetric(10, 8))).show(ui, |ui| {
            commands.extend(self.transport.ui(ui, &state, &mut open));
        });
        if open != before {
            self.detail = Some(open);
        }
        Panel::bottom("notice").exact_size(28.0).frame(frame(Margin::symmetric(12, 4))).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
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
                        commands.extend(detail::ui(ui, strip, state.strip(strip)));
                    });
                },
            );
        }
        CentralPanel::default().frame(frame(Margin::symmetric(10, 4))).show(ui, |ui| {
            commands.extend(self.mixer.ui(ui, &state));
            if state.link != Link::Online && mixer::absent(ui, &state) {
                commands.push(Command::Identify);
            }
        });
        for command in commands {
            if let Err(error) = desk.send(command) {
                self.error = Some((error.to_string(), now + ERROR_TIME));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(ERROR_TIME));
            }
        }
    }
}
