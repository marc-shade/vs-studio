//! Sixteen tracks and ten inputs side by side.

use crate::{
    theme,
    widgets::{self, Ballistics, Lit},
};
use egui::{
    Align, Align2, Frame, Layout, Margin, Popup, Rangef, Rect, RichText, Role, ScrollArea, Sense, Ui,
    WidgetInfo, vec2,
};
use vs_engine::{Command, Link, State, StripState, Value};
use vs_proto::{Param, STRIPS, Strip, TrackStatus, level_db};

const NARROWEST: f32 = 56.0;
const WIDEST: f32 = 92.0;
const GAP: f32 = 2.0;
const GROUP_GAP: f32 = 14.0;
const SCALE: f32 = 26.0;
/// Height of everything in a strip except the fader.
const FIXED: f32 = 194.0;
const SHORTEST_FADER: f32 = 120.0;

#[derive(Default)]
pub struct Mixer {
    meters: [Ballistics; STRIPS],
    /// The strip whose other settings are shown, by its index.
    selected: usize,
    /// It was chosen with a key, so bring it into view.
    reveal: bool,
}

pub fn title(strip: Strip) -> String {
    match strip {
        Strip::Track(n) => format!("Track {}", n + 1),
        Strip::Input(n) => format!("Input {}", n + 1),
    }
}

impl Mixer {
    pub fn selected(&self) -> Strip {
        Strip::from_index(self.selected).expect("only strips are selected")
    }

    /// Selects the strip `by` places to the right.
    pub fn step(&mut self, by: isize) {
        let next = self.selected.saturating_add_signed(by).min(STRIPS - 1);
        self.reveal |= next != self.selected;
        self.selected = next;
    }

    /// Draws the strips and returns what the user asked for.
    pub fn ui(&mut self, ui: &mut Ui, state: &State) -> Vec<Command> {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        let metering = state.link == Link::Online && state.meters_on.get() == Some(1);
        let mut moving = false;
        for (meter, strip) in self.meters.iter_mut().zip(&state.strips) {
            moving |= meter.advance(strip.meter, dt);
        }
        if moving {
            ui.ctx().request_repaint();
        }

        let mut commands = Vec::new();
        let around = SCALE + GROUP_GAP + GAP * STRIPS as f32;
        let width = ((ui.available_width() - around) / STRIPS as f32).floor().clamp(NARROWEST, WIDEST);
        ScrollArea::horizontal().auto_shrink(false).show(ui, |ui| {
            let fader = (ui.available_height() - FIXED).max(SHORTEST_FADER);
            ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
                ui.spacing_mut().item_spacing = vec2(GAP, 0.0);
                let mut meters = Rangef::NOTHING;
                for strip in Strip::all() {
                    if strip == Strip::Input(0) {
                        ui.add_space(GROUP_GAP);
                    }
                    let reading = metering.then(|| self.meters[strip.index()]);
                    let online = state.link == Link::Online;
                    let selected = strip.index() == self.selected;
                    let before = commands.len();
                    let drawn = ui.push_id(strip.index(), |ui| {
                        ui.add_enabled_ui(online, |ui| {
                            strip_ui(
                                ui,
                                strip,
                                state.strip(strip),
                                reading,
                                vec2(width, fader),
                                selected,
                                &mut commands,
                            )
                        })
                        .inner
                    });
                    let head;
                    (meters, head) = drawn.inner;
                    if head || commands.len() > before {
                        self.selected = strip.index();
                    }
                    if selected && std::mem::take(&mut self.reveal) {
                        drawn.response.scroll_to_me(None);
                    }
                }
                let (rect, _) = ui.allocate_exact_size(vec2(SCALE, FIXED + fader), Sense::hover());
                widgets::meter_scale(ui, Rect::from_x_y_ranges(rect.x_range(), meters));
            });
        });
        commands
    }
}

/// Draws one strip. Returns where its meter is, and whether it was selected.
fn strip_ui(
    ui: &mut Ui,
    strip: Strip,
    state: &StripState,
    reading: Option<Ballistics>,
    size: egui::Vec2,
    selected: bool,
    commands: &mut Vec<Command>,
) -> (Rangef, bool) {
    let (fill, prefix) = match strip {
        Strip::Track(_) => (theme::STRIP, "TR"),
        Strip::Input(_) => (theme::STRIP_INPUT, "IN"),
    };
    let name = title(strip);
    let set = |param, value| Command::Set { strip, param, value };
    Frame::new()
        .fill(fill)
        .inner_margin(Margin::symmetric(5, 6))
        .show(ui, |ui| {
            let width = size.x - 10.0;
            ui.set_width(width);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing = vec2(3.0, 4.0);
                let (head, choose) = ui.allocate_exact_size(vec2(width, 18.0), Sense::click());
                let label = format!("Select {name}");
                choose.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, &label));
                if selected || choose.hovered() || choose.has_focus() {
                    let colour = if selected { theme::LCD } else { theme::BUTTON };
                    ui.painter().rect_filled(head.expand2(vec2(3.0, 2.0)), theme::ROUND, colour);
                }
                let number = strip.to_string()[1..].to_owned();
                let painter = ui.painter();
                let group = state[Param::FaderGroup].get().filter(|g| *g > 0);
                let (mark, colour) =
                    group.map_or((prefix.into(), theme::FAINT), |g| (format!("G{g}"), theme::LCD));
                let colour = if selected { theme::ON_LIT } else { colour };
                painter.text(head.left_center(), Align2::LEFT_CENTER, mark, theme::text(10.0), colour);
                painter.text(
                    head.right_center(),
                    Align2::RIGHT_CENTER,
                    number,
                    theme::digits(16.0),
                    if selected { theme::ON_LIT } else { theme::TEXT },
                );

                if let Strip::Track(track) = strip {
                    status_ui(ui, width, &name, track, state, commands);
                } else {
                    ui.allocate_exact_size(vec2(width, 16.0), Sense::hover());
                }
                if let Some(value) = widgets::pan(ui, width, &format!("{name} pan"), state[Param::Pan]) {
                    commands.push(set(Param::Pan, value));
                }
                switches_ui(ui, width, strip, &name, state, commands);
                ui.add_space(2.0);
                let top = ui.cursor().top();
                let fader = format!("{name} level");
                if let Some(value) =
                    widgets::fader(ui, vec2(width, size.y), &fader, state[Param::Level], reading)
                {
                    commands.push(set(Param::Level, value));
                }
                level_ui(ui, width, state[Param::Level]);
                (Rangef::new(top, top + size.y), choose.clicked())
            })
            .inner
        })
        .inner
}

/// The recorder's coloured track button: what the track does now.
fn status_ui(
    ui: &mut Ui,
    width: f32,
    name: &str,
    track: u8,
    state: &StripState,
    commands: &mut Vec<Command>,
) {
    let now = state.track_status();
    let describe = |status| match status {
        TrackStatus::Play => ("PLAY", "Play", theme::PLAY),
        TrackStatus::Arm => ("ARMED", "Arm for recording", theme::RECORD),
        TrackStatus::Source => ("SRC", "Pass the source", theme::SOURCE),
        TrackStatus::Mute => ("MUTED", "Mute", theme::MUTE),
    };
    let (text, colour) = now.map_or(("--", theme::FAINT), |s| (describe(s).0, describe(s).2));
    let sense = if now.is_some() { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 16.0), sense);
    let label = format!("{name} status: {text}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, now.is_some(), &label));
    if response.hovered() {
        ui.painter().rect_filled(rect, theme::ROUND, theme::BUTTON);
    }
    let colour =
        if matches!(state[Param::Status], Value::Sent(_)) { colour.gamma_multiply(0.55) } else { colour };
    let bar = Rect::from_min_size(rect.min, vec2(3.0, rect.height()));
    ui.painter().rect_filled(bar, theme::ROUND, colour);
    ui.painter().text(
        rect.left_center() + vec2(7.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        theme::text(10.0),
        if now.is_some() { colour } else { theme::FAINT },
    );
    Popup::menu(&response).show(|ui| {
        for status in [TrackStatus::Play, TrackStatus::Arm, TrackStatus::Source, TrackStatus::Mute] {
            if ui.selectable_label(now == Some(status), describe(status).1).clicked() {
                commands.push(Command::Track { track, status });
                ui.close();
            }
        }
    });
}

fn switches_ui(
    ui: &mut Ui,
    width: f32,
    strip: Strip,
    name: &str,
    state: &StripState,
    commands: &mut Vec<Command>,
) {
    let is = |wanted| Lit::when(state[Param::Status], |v| TrackStatus::from_register(v) == Some(wanted));
    let row = vec2(width, 22.0);
    match strip {
        Strip::Track(track) => {
            let armed = is(TrackStatus::Arm);
            if widgets::lamp(ui, row, "ARM", &format!("Arm {name}"), armed, theme::RECORD).clicked() {
                let status = if armed.is_on() { TrackStatus::Play } else { TrackStatus::Arm };
                commands.push(Command::Track { track, status });
            }
        }
        Strip::Input(_) => {
            ui.allocate_exact_size(row, Sense::hover());
        }
    }
    ui.horizontal(|ui| {
        let half = vec2((width - 3.0) / 2.0, 22.0);
        let channel = Lit::from(state[Param::Mute]);
        let muted = match strip {
            Strip::Track(_) => channel.or(is(TrackStatus::Mute)),
            Strip::Input(_) => channel,
        };
        if widgets::lamp(ui, half, "M", &format!("Mute {name}"), muted, theme::MUTE).clicked() {
            // A track can be muted in two places. Unmuting clears both.
            let mute = |value| Command::Set { strip, param: Param::Mute, value };
            match strip {
                Strip::Input(_) => commands.push(mute(u8::from(!muted.is_on()))),
                Strip::Track(track) if muted.is_on() => {
                    if channel.is_on() {
                        commands.push(mute(0));
                    }
                    if state.track_status() == Some(TrackStatus::Mute) {
                        commands.push(Command::Track { track, status: TrackStatus::Play });
                    }
                }
                Strip::Track(track) => {
                    commands.push(Command::Track { track, status: TrackStatus::Mute });
                }
            }
        }
        let solo = Lit::from(state[Param::Solo]);
        if widgets::lamp(ui, half, "S", &format!("Solo {name}"), solo, theme::SOLO).clicked() {
            let value = u8::from(!solo.is_on());
            commands.push(Command::Set { strip, param: Param::Solo, value });
        }
    });
}

/// The value, and its level where the recorder's manual gives one.
fn level_ui(ui: &mut Ui, width: f32, level: Value) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 28.0), Sense::hover());
    let number = level.get().map_or("--".into(), |v| v.to_string());
    let colour = widgets::readout_colour(level);
    let painter = ui.painter();
    painter.text(rect.center_top(), Align2::CENTER_TOP, number, theme::digits(14.0), colour);
    if let Some(db) = level.get().and_then(level_db) {
        painter.text(rect.center_bottom(), Align2::CENTER_BOTTOM, db, theme::text(10.0), theme::DIM);
    }
}

/// What to show instead of the desk while there is no recorder.
pub fn absent(ui: &mut Ui, state: &State) -> bool {
    let mut again = false;
    let area = egui::Area::new(egui::Id::unique("no recorder")).anchor(Align2::CENTER_CENTER, [0.0, 20.0]);
    area.show(ui.ctx(), |ui| {
        Frame::window(ui.style()).inner_margin(24).show(ui, |ui| {
            ui.set_width(380.0);
            ui.vertical_centered(|ui| {
                let heading = match state.link {
                    Link::Lost => "No connection",
                    Link::Connecting => "Looking for the VS-1680",
                    _ => "The VS-1680 is not answering",
                };
                ui.label(RichText::new(heading).font(theme::text(18.0)));
                ui.add_space(4.0);
                ui.label(RichText::new(&state.notice).color(theme::DIM));
                if state.link == Link::Silent {
                    ui.add_space(10.0);
                    again = ui.button("Try again").clicked();
                }
            });
        });
    });
    again
}
