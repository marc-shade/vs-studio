//! Everything else about the selected strip: EQ, sends and inserts.

use crate::{
    effects::unit_name,
    mixer::title,
    theme,
    widgets::{self, Lit, Setting},
};
use egui::{Align, Layout, Response, ScrollArea, Ui, Vec2, vec2};
use vs_engine::{Command, State, StripState, Value};
use vs_proto::{Bus, INSERT_MODES, InsertPart, Param, SEND_SWITCH, SendPart, Strip, Unit};

const KNOB: f32 = 50.0;
const GAP: f32 = 4.0;
const ROW: f32 = 22.0;
pub const HEIGHT: f32 = 132.0;

struct Panel<'a> {
    strip: Strip,
    name: String,
    state: &'a StripState,
    desk: &'a State,
    /// Whether the EQ has no middle band.
    two_bands: bool,
    /// Added to the titles of what belongs to a linked pair.
    pair: String,
    commands: Vec<Command>,
}

/// Draws the settings of one strip and returns what the user changed.
pub fn ui(ui: &mut Ui, strip: Strip, state: &State) -> Vec<Command> {
    let mut panel = Panel {
        strip,
        name: title(strip),
        state: state.strip(strip),
        desk: state,
        two_bands: state.eq_mode == Value::Reported(0),
        pair: String::new(),
        commands: Vec::new(),
    };
    // A knob belongs to its strip: a drag must not go on with the next one.
    ui.push_id(strip.index(), |ui| {
        ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                panel.strip_group(ui);
                for unit in Unit::ALL {
                    panel.insert_group(ui, unit);
                }
                panel.share(state);
                panel.eq_group(ui);
                for bus in Bus::ALL {
                    panel.send_group(ui, bus);
                }
            });
        });
    });
    panel.commands
}

impl<'a> Panel<'a> {
    /// Goes on with the strip that has the EQ and sends of this one.
    fn share(&mut self, state: &'a State) {
        let leader = state.leader(self.strip).unwrap_or(self.strip);
        if self.state[Param::Link].get() == Some(1) {
            let first = leader.index() % 16 + 1;
            self.pair = format!(" {first}+{}", first + 1);
        }
        (self.strip, self.name, self.state) = (leader, title(leader), state.strip(leader));
    }

    fn set(&mut self, param: Param, value: Option<u8>) {
        self.commands.extend(value.map(|value| Command::Set { strip: self.strip, param, value }));
    }

    fn knob(&mut self, ui: &mut Ui, param: Param, caption: &str, name: &str, home: u8) {
        let name = format!("{} {name}", self.name);
        let setting = Setting::of(self.desk, self.strip, param, home);
        let value = widgets::strip_knob(ui, KNOB, &name, caption, &setting);
        self.set(param, value);
    }

    fn lamp(&mut self, ui: &mut Ui, param: Param, text: &str, name: &str, size: Vec2) {
        let lit = Lit::from(self.state[param]);
        let name = format!("{} {name}", self.name);
        if widgets::lamp(ui, size, text, &name, lit, theme::PLAY).clicked() {
            self.set(param, Some(u8::from(!lit.is_on())));
        }
    }

    /// Phase and fader group, which the desk has no room for.
    fn strip_group(&mut self, ui: &mut Ui) {
        let title = self.name.to_uppercase();
        group(ui, &title, 78.0, |ui| {
            self.lamp(ui, Param::Phase, "PHASE", "phase inverted", vec2(78.0, ROW));
            let now = self.state[Param::FaderGroup];
            let text = match now.get() {
                None => "Group --".into(),
                Some(0) => "No group".into(),
                Some(group) => format!("Group {group}"),
            };
            let name = format!("{} fader group", self.name);
            let choice =
                widgets::choice(ui, vec2(78.0, ROW), &name, &text, Param::FaderGroup, now, theme::LCD);
            self.set(Param::FaderGroup, choice);
        });
    }

    fn eq_group(&mut self, ui: &mut Ui) {
        let bands = if self.two_bands { " 2-BAND" } else { "" };
        let knobs = if self.two_bands { 4.0 } else { 7.0 };
        let heading = format!("EQ{}{bands}", self.pair);
        group(ui, &heading, knobs * KNOB + (knobs - 1.0) * GAP, |ui| {
            self.lamp(ui, Param::EqOn, "EQ ON", "EQ", vec2(2.0 * KNOB + GAP, ROW));
            ui.horizontal(|ui| {
                for (param, caption, name) in [
                    (Param::LowFreq, "Low freq", "low frequency"),
                    (Param::LowGain, "Low gain", "low gain"),
                    (Param::MidFreq, "Mid freq", "middle frequency"),
                    (Param::MidGain, "Mid gain", "middle gain"),
                    (Param::MidQ, "Mid Q", "middle Q"),
                    (Param::HighFreq, "High freq", "high frequency"),
                    (Param::HighGain, "High gain", "high gain"),
                ] {
                    if self.two_bands && param.is_mid_band() {
                        continue;
                    }
                    self.knob(ui, param, caption, name, 64);
                }
            });
        });
    }

    fn send_group(&mut self, ui: &mut Ui, bus: Bus) {
        let to = match bus {
            Bus::Fx(unit) => format!("{} send", unit_name(unit)),
            Bus::Aux => "AUX send".into(),
        };
        let width = 2.0 * KNOB + GAP;
        let heading = format!("{}{}", to.to_uppercase(), self.pair);
        group(ui, &heading, width, |ui| {
            let param = Param::Send(bus, SendPart::Switch);
            let now = self.state[param];
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (value, text) in (0..).zip(SEND_SWITCH) {
                    let lit = Lit::when(now, |v| v == value);
                    let colour = if value == 0 { theme::DIM } else { theme::PLAY };
                    let name = format!("{} {to} {}", self.name, text.to_lowercase());
                    let size = vec2((width - 4.0) / 3.0, ROW);
                    if widgets::lamp(ui, size, text, &name, lit, colour).clicked() && !lit.is_on() {
                        self.set(param, Some(value));
                    }
                }
            });
            ui.horizontal(|ui| {
                self.knob(ui, Param::Send(bus, SendPart::Level), "Level", &format!("{to} level"), 0);
                self.knob(ui, Param::Send(bus, SendPart::Pan), "Pan", &format!("{to} pan"), 64);
            });
        });
    }

    fn insert_group(&mut self, ui: &mut Ui, unit: Unit) {
        let insert = format!("{} insert", unit_name(unit));
        let width = 2.0 * KNOB + GAP;
        group(ui, &insert.to_uppercase(), width, |ui| {
            let param = Param::Insert(unit, InsertPart::Mode);
            let now = self.state[param];
            let text = now.get().and_then(|v| INSERT_MODES.get(usize::from(v))).copied().unwrap_or("--");
            let name = format!("{} {insert}", self.name);
            let choice = widgets::choice(ui, vec2(width, ROW), &name, text, param, now, theme::PLAY);
            self.set(param, choice);
            ui.horizontal(|ui| {
                for (part, caption, name) in
                    [(InsertPart::Send, "Send", "send"), (InsertPart::Return, "Return", "return")]
                {
                    self.knob(ui, Param::Insert(unit, part), caption, &format!("{insert} {name}"), 7);
                }
            });
        });
    }
}

/// All groups are as high as the ones with knobs.
fn group(ui: &mut Ui, title: &str, width: f32, add: impl FnOnce(&mut Ui)) {
    widgets::group(ui, title, width, 12.0 + GAP + ROW + GAP + 60.0, add);
}

/// The button that opens and closes the panel.
pub fn fold(ui: &mut Ui, open: bool) -> Response {
    let name = "Show EQ, sends and inserts of the selected strip (E)";
    widgets::lamp(ui, vec2(72.0, 30.0), "EQ / FX", name, Lit::Shown(open), theme::LCD)
}
