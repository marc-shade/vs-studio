//! The four effect units: what each one runs, and every field of it.

use crate::{
    theme,
    widgets::{self, Dial, Lit},
};
use egui::{
    Align, Align2, Button, DragValue, Layout, Popup, RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui,
    WidgetInfo, vec2,
};
use vs_engine::{Command, EffectState, State, Value};
use vs_proto::{Algorithm, Field, INSERT_DB, PATCHES, Unit, UnitParam};

/// Room for one field: a caption of two lines over a knob.
const CELL: f32 = 78.0;
const CAPTION: f32 = 26.0;
const GAP: f32 = 4.0;
const ROW: f32 = 22.0;
const MARGIN: f32 = 12.0;

/// Something that replaces all fields of a unit.
#[derive(Clone, Copy, PartialEq)]
enum Load {
    Algorithm(u8),
    Patch(u16),
}

pub struct Effects {
    unit: Unit,
    patch: u16,
    /// The question before a load. It is about the song of this epoch.
    asking: Option<(Unit, Load)>,
    epoch: u64,
}

impl Default for Effects {
    fn default() -> Self {
        Self { unit: Unit::Fx1, patch: 0, asking: None, epoch: 0 }
    }
}

/// Fields that belong together, with their places in the algorithm's list.
struct Group<'a> {
    title: String,
    /// Words all its names start with, left out of the captions.
    common: usize,
    fields: Vec<(u8, &'a Field)>,
}

impl Effects {
    /// Chooses another unit with the arrow keys.
    pub fn step(&mut self, by: isize) {
        let last = Unit::ALL.len() as isize - 1;
        self.unit = Unit::ALL[(self.unit as isize + by).clamp(0, last) as usize];
    }

    pub fn ui(&mut self, ui: &mut Ui, state: &State, online: bool) -> Vec<Command> {
        let mut commands = Vec::new();
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        self.units(ui, state);
        let (unit, effect) = (self.unit, state.effect(self.unit));
        // A knob belongs to its unit and algorithm: a drag must not go on
        // with the one that takes its place.
        ui.push_id((unit, effect.algorithm), |ui| {
            ui.add_enabled_ui(online, |ui| {
                self.settings(ui, effect, &mut commands);
                let algorithm = effect.algorithm.and_then(Algorithm::get);
                if let Some(algorithm) = algorithm {
                    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                        fields(ui, unit, effect, algorithm, &mut commands);
                    });
                } else if online {
                    ui.add_space(24.0);
                    ui.label(RichText::new(absent(unit, effect)).color(theme::DIM));
                }
            });
        });
        self.ask(ui, state, &mut commands);
        commands
    }

    fn units(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            let width = ((ui.available_width() - 3.0 * GAP) / 4.0).min(300.0);
            for unit in Unit::ALL {
                let effect = state.effect(unit);
                let name = match (effect.algorithm, effect.silent) {
                    (Some(_), _) => effect.name.as_str(),
                    (None, true) => "No answer",
                    (None, false) => "--",
                };
                let (rect, response) = ui.allocate_exact_size(vec2(width, 40.0), Sense::click());
                let chosen = self.unit == unit;
                let label = format!("{}: {name}", unit_name(unit));
                response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, chosen, &label));
                let painter = ui.painter();
                let fill = if response.hovered() { theme::BUTTON_HOVER } else { theme::STRIP };
                painter.rect_filled(rect, theme::ROUND, fill);
                if chosen {
                    painter.rect_stroke(rect, theme::ROUND, Stroke::new(1.5, theme::LCD), StrokeKind::Inside);
                }
                let ink = if chosen { theme::LCD } else { theme::DIM };
                let at = rect.shrink(10.0);
                let (left, centre) = (Align2::LEFT_CENTER, at.left_center());
                painter.text(centre, left, unit_name(unit), theme::text(11.0), ink);
                let ink = if effect.algorithm.is_some() { theme::TEXT } else { theme::FAINT };
                painter.text(centre + vec2(32.0, 0.0), left, name, theme::text(14.0), ink);
                widgets::focus_ring(ui, &response, rect);
                if response.on_hover_text(label).clicked() {
                    self.unit = unit;
                }
            }
        });
    }

    /// What every unit has, whatever it runs.
    fn settings(&mut self, ui: &mut Ui, effect: &EffectState, commands: &mut Vec<Command>) {
        let unit = self.unit;
        let mut set = |param: UnitParam, value: Option<u8>| {
            commands.extend(value.map(|value| Command::SetUnit { unit, param, value }));
        };
        let dial = |ui: &mut Ui, param: UnitParam, caption: &str, name: &str, home: i16| {
            let name = format!("{} {name}", unit_name(unit));
            let dial = Dial {
                name: &name,
                caption,
                caption_height: 14.0,
                low: 0,
                high: param.high().into(),
                home: Some(home),
                text: &|v| param.text(v as u8),
                waiting: None,
            };
            widgets::knob(ui, CELL, &dial, effect[param].map(i16::from)).map(|v| v as u8)
        };
        ui.horizontal(|ui| {
            widgets::group(ui, "EFFECT", 190.0, 60.0, |ui| {
                let runs = effect.algorithm.and_then(Algorithm::get);
                let text = match (runs, effect.algorithm) {
                    (Some(algorithm), _) => algorithm.name.clone(),
                    (None, Some(other)) => format!("Unknown effect {other}"),
                    (None, None) => "--".into(),
                };
                let button =
                    ui.add_enabled(!effect.silent, Button::new(text).min_size(vec2(190.0, ROW)).truncate());
                let button = button.on_hover_text("Load another effect");
                Popup::menu(&button).show(|ui| {
                    ScrollArea::vertical().max_height(440.0).show(ui, |ui| {
                        for algorithm in Algorithm::all().iter().filter(|a| unit.can_run(a.number)) {
                            let now = effect.algorithm == Some(algorithm.number.into());
                            let text = format!("{}  {}", algorithm.number, algorithm.name);
                            if ui.selectable_label(now, text).clicked() {
                                self.asking = Some((unit, Load::Algorithm(algorithm.number)));
                                ui.close();
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    ui.set_min_height(26.0);
                    let label = ui.label(RichText::new("Patch").color(theme::DIM));
                    let value = DragValue::new(&mut self.patch).range(0..=PATCHES - 1).speed(0.2);
                    ui.add(value).labelled_by(label.id);
                    let exists = unit.patch(self.patch).is_some();
                    if ui.add_enabled(exists && !effect.silent, Button::new("Load patch...")).clicked() {
                        self.asking = Some((unit, Load::Patch(self.patch)));
                    }
                });
            });
            widgets::group(ui, "RETURN", CELL, 60.0, |ui| {
                set(UnitParam::Return, dial(ui, UnitParam::Return, "Level", "return level", 100));
            });
            widgets::group(ui, "MASTER INSERT", 3.0 * CELL + 2.0 * GAP, 60.0, |ui| {
                ui.horizontal(|ui| {
                    let lit = Lit::from(effect.insert);
                    let name = format!("{} master insert", unit_name(unit));
                    let text = if lit.is_on() { "ON" } else { "OFF" };
                    if widgets::lamp(ui, vec2(CELL, ROW), text, &name, lit, theme::PLAY).clicked() {
                        set(UnitParam::Insert, Some(u8::from(!lit.is_on())));
                    }
                    let zero = INSERT_DB.iter().position(|db| *db == 0).expect("0 dB is in the list") as i16;
                    let (send, back) = (UnitParam::InsertSend, UnitParam::InsertReturn);
                    set(send, dial(ui, send, "Send", "master insert send", zero));
                    set(back, dial(ui, back, "Return", "master insert return", zero));
                });
            });
        });
    }

    fn ask(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        if std::mem::replace(&mut self.epoch, state.epoch) != state.epoch {
            self.asking = None;
        }
        let Some((unit, load)) = self.asking else {
            return;
        };
        let name = match load {
            Load::Algorithm(number) => Algorithm::all()[usize::from(number)].name.clone(),
            Load::Patch(number) => format!("patch {number}"),
        };
        let title = format!("Load {name} into {}?", unit_name(unit));
        let possible = state.at_rest();
        let text = "This replaces all settings of the effect. To keep them, save them as a patch on the \
                    recorder first.";
        let text = if possible {
            text
        } else {
            "Stop the recorder first. Effects are loaded only while it stands still."
        };
        let Some(yes) = widgets::question(ui, "load effect", &title, text, "Load", possible) else {
            return;
        };
        self.asking = None;
        if yes {
            commands.push(match load {
                Load::Algorithm(number) => Command::Algorithm { unit, number, confirmed: true },
                Load::Patch(number) => Command::Patch { unit, number, confirmed: true },
            });
        }
    }
}

pub fn unit_name(unit: Unit) -> &'static str {
    ["FX1", "FX2", "FX3", "FX4"][unit as usize]
}

fn absent(unit: Unit, effect: &EffectState) -> String {
    let name = unit_name(unit);
    match (effect.silent, effect.algorithm) {
        (true, _) if matches!(unit, Unit::Fx2 | Unit::Fx4) => format!(
            "{name} does not answer. Its effect board is missing, or {} runs an effect that needs both.",
            unit_name(unit.partner())
        ),
        (true, _) => format!("{name} does not answer. Its effect board may be missing."),
        (_, Some(other)) => format!("{name} runs effect {other}, which VS Studio does not know."),
        _ => format!("Reading {name}..."),
    }
}

/// Neighbours in the list with the same word before the colon.
fn groups(algorithm: &Algorithm) -> Vec<Group<'_>> {
    let mut groups: Vec<(Option<&str>, Group<'_>)> = Vec::new();
    for (i, field) in (0..).zip(&algorithm.fields) {
        let part = field.split_name().0;
        if groups.last().is_none_or(|(of, _)| *of != part) {
            let title = match (part, groups.is_empty()) {
                (Some(part), _) => part.to_uppercase(),
                (None, true) => algorithm.name.to_uppercase(),
                (None, false) => "MORE".into(),
            };
            groups.push((part, Group { title, common: 0, fields: Vec::new() }));
        }
        groups.last_mut().expect("just added").1.fields.push((i, field));
    }
    for (_, group) in &mut groups {
        let names: Vec<Vec<&str>> =
            group.fields.iter().map(|(_, f)| f.split_name().1.split(' ').collect()).collect();
        if names.len() > 2 {
            let same = |n: &usize| names.iter().all(|name| name.len() > n + 1 && name[*n] == names[0][*n]);
            group.common = (0..).take_while(same).count();
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// Groups side by side while they fit. One too wide for the window gets rows.
fn fields(ui: &mut Ui, unit: Unit, effect: &EffectState, algorithm: &Algorithm, commands: &mut Vec<Command>) {
    let available = ui.available_width();
    let width = |cells: usize| cells as f32 * (CELL + GAP) - GAP;
    let most = (((available - MARGIN + GAP) / (CELL + GAP)) as usize).max(1);
    let mut rows: Vec<(f32, Vec<(usize, Group<'_>)>)> = Vec::new();
    for group in groups(algorithm) {
        let cells = group.fields.len().min(most);
        let needs = width(cells) + MARGIN + GAP;
        match rows.last_mut().filter(|(used, _)| used + needs <= available + GAP) {
            Some((used, row)) => {
                *used += needs;
                row.push((cells, group));
            }
            None => rows.push((needs, vec![(cells, group)])),
        }
    }
    for (_, row) in rows {
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            for (cells, group) in row {
                widgets::group(ui, &group.title, width(cells), 0.0, |ui| {
                    for line in group.fields.chunks(cells) {
                        ui.horizontal(|ui| {
                            for (i, field) in line {
                                let value = effect.values.get(usize::from(*i)).copied().unwrap_or_default();
                                if let Some(value) = cell(ui, unit, field, group.common, value) {
                                    let (algorithm, field) = (algorithm.number, *i);
                                    commands.push(Command::Effect { unit, algorithm, field, value });
                                }
                            }
                        });
                    }
                });
            }
        });
    }
}

fn cell(ui: &mut Ui, unit: Unit, field: &Field, common: usize, value: Value<i16>) -> Option<i16> {
    let name = format!("{} {}", unit_name(unit), field.name);
    let caption = field.split_name().1.splitn(common + 1, ' ').last().unwrap_or_default();
    if !field.is_switch() {
        let dial = Dial {
            name: &name,
            caption,
            caption_height: CAPTION,
            low: field.low,
            high: field.high,
            home: None,
            text: &|v| v.to_string(),
            waiting: None,
        };
        return widgets::knob(ui, CELL, &dial, value);
    }
    let lit = Lit::when(value, |v| v != 0);
    ui.allocate_ui(vec2(CELL, CAPTION + widgets::KNOB_HEIGHT), |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let (rect, _) = ui.allocate_exact_size(vec2(CELL, CAPTION), Sense::hover());
            widgets::caption(ui, rect, caption);
            let text = if lit.is_on() { "ON" } else { "OFF" };
            widgets::lamp(ui, vec2(CELL, ROW), text, &name, lit, theme::PLAY).clicked()
        })
        .inner
    })
    .inner
    .then_some(i16::from(!lit.is_on()))
}
