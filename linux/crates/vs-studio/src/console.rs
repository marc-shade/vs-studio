//! The whole window, drawn from a recorder state.

use crate::{
    mixer::{self, Mixer},
    theme,
    transport::Transport,
};
use egui::{CentralPanel, Frame, Margin, Panel, RichText, Ui};
use vs_engine::{Command, Link, State};
use vs_link::Desk;

/// How long an error stays in front of the recorder's own messages.
const ERROR_TIME: f64 = 5.0;

#[derive(Default)]
pub struct Console {
    transport: Transport,
    mixer: Mixer,
    error: Option<(String, f64)>,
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

    pub fn ui(&mut self, ui: &mut Ui, desk: &dyn Desk) {
        let state = desk.state();
        let now = ui.input(|i| i.time);
        self.let_go(ui, &state);
        let mut commands = Vec::new();
        let frame = |margin| Frame::new().fill(theme::DESK).inner_margin(margin);
        Panel::top("transport").exact_size(76.0).frame(frame(Margin::symmetric(10, 8))).show(ui, |ui| {
            commands.extend(self.transport.ui(ui, &state));
        });
        Panel::bottom("notice").exact_size(28.0).frame(frame(Margin::symmetric(12, 4))).show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                match self.error.as_ref().filter(|(_, until)| now < *until) {
                    Some((text, _)) => ui.label(RichText::new(text).color(theme::RECORD)),
                    None => ui.label(RichText::new(&state.notice).color(theme::DIM)),
                };
            });
        });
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
