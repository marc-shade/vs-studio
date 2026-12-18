//! Which of its 16 V-Tracks each track plays and records.

use crate::{
    mixer::title,
    theme,
    widgets::{self, Lit},
};
use egui::{Align2, RichText, ScrollArea, Sense, Ui, vec2};
use vs_engine::{Command, Link, State};
use vs_proto::{Param, Strip};

const LABEL: f32 = 78.0;
const GAP: f32 = 3.0;

pub fn ui(ui: &mut Ui, state: &State) -> Vec<Command> {
    let mut commands = Vec::new();
    let rest = state.at_rest();
    let online = state.link == Link::Online;
    let text = if rest || !online {
        "Each track plays and records one of its 16 V-Tracks."
    } else {
        "Stop the recorder to change V-Tracks."
    };
    ui.label(RichText::new(text).color(if rest || !online { theme::DIM } else { theme::MUTE }));
    let width = ((ui.available_width() - LABEL) / 16.0 - GAP).floor().clamp(30.0, 92.0);
    let height = (ui.available_height() / 16.0 - GAP).floor().clamp(20.0, 38.0);
    ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        ui.add_enabled_ui(online && rest, |ui| {
            for strip in (0..16).map(Strip::Track) {
                let now = state.strip(strip)[Param::Take];
                let name = title(strip);
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(vec2(LABEL - GAP, height), Sense::hover());
                    let at = rect.left_center();
                    ui.painter().text(at, Align2::LEFT_CENTER, &name, theme::text(12.0), theme::DIM);
                    for take in 0..16 {
                        let lit = Lit::when(now, |v| v == take);
                        let number = (take + 1).to_string();
                        let label = format!("{name} V-Track {number}");
                        let size = vec2(width, height);
                        let pressed = widgets::lamp(ui, size, &number, &label, lit, theme::LCD).clicked();
                        if pressed && !lit.is_on() {
                            commands.push(Command::Set { strip, param: Param::Take, value: take });
                        }
                    }
                });
            }
        });
    });
    commands
}
