//! Which strip feeds which of the 16 recording busses.

use crate::{
    mixer::title,
    theme,
    widgets::{self, Lit},
};
use egui::{
    Align, Align2, Button, Layout, Modal, Popup, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit,
    Ui, WidgetInfo, pos2, vec2,
};
use vs_engine::{Command, Link, State};
use vs_link::{BEFORE_RESTORE, Desk, RouteFiles};
use vs_proto::{BUSSES, Param, Routes, Row, STRIPS, Strip};

const LABEL: f32 = 52.0;
const HEAD: f32 = 22.0;
const GAP: f32 = 2.0;
const GROUP_GAP: f32 = 14.0;

pub struct Routing {
    files: Result<RouteFiles, String>,
    name: String,
    /// The question before a restore, for this file.
    asking: Option<(String, Routes)>,
    /// A restore on its way, and the number of its command.
    wanted: Option<(u64, Routes)>,
    /// How the last save or restore ended. False when it went wrong.
    told: Option<(bool, String)>,
}

impl Default for Routing {
    fn default() -> Self {
        Self::new(RouteFiles::open())
    }
}

impl Routing {
    pub fn new(files: Result<RouteFiles, String>) -> Self {
        Self { files, name: String::new(), asking: None, wanted: None, told: None }
    }

    /// Sees how a restore ends, on whatever page. Returns what went wrong.
    pub fn follow(&mut self, state: &State) -> Option<String> {
        let (number, routes) = self.wanted?;
        if state.link == Link::Online && (state.commands < number || state.restoring.is_some()) {
            return None;
        }
        self.wanted = None;
        if state.routes() == Some(routes) {
            self.told = Some((true, "Restored. The recorder confirmed all 416 switches.".into()));
            return None;
        }
        let text = format!(
            "The routing may be restored only in part. \"{BEFORE_RESTORE}\" has the one from before."
        );
        self.told = Some((false, text.clone()));
        Some(text)
    }

    pub fn ui(&mut self, ui: &mut Ui, state: &State, desk: &dyn Desk) -> Vec<Command> {
        let mut commands = Vec::new();
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 26.0),
            Layout::left_to_right(Align::Center),
            |ui| self.files_ui(ui, state),
        );
        ui.add_space(4.0);
        ui.add_enabled_ui(state.link == Link::Online && state.restoring.is_none(), |ui| {
            grid(ui, state, &mut commands);
        });
        self.ask(ui, state, desk);
        commands
    }

    fn files_ui(&mut self, ui: &mut Ui, state: &State) {
        let files = match &self.files {
            Ok(files) => files,
            Err(why) => {
                ui.label(RichText::new(why).color(theme::RECORD));
                return;
            }
        };
        let routes = state.routes().filter(|_| state.link == Link::Online && state.restoring.is_none());
        ui.set_min_height(26.0);
        let label = ui.label(RichText::new("Name").color(theme::DIM));
        ui.add(TextEdit::singleline(&mut self.name).desired_width(180.0)).labelled_by(label.id);
        let save = ui.add_enabled(routes.is_some() && !self.name.trim().is_empty(), Button::new("Save"));
        if let Some(routes) = routes.filter(|_| save.clicked()) {
            let name = self.name.trim();
            self.told = Some(match files.save(name, &routes, state.device) {
                Ok(_) => (true, format!("Saved as \"{name}\".")),
                Err(why) => (false, why),
            });
        }
        let restore = ui.add_enabled(routes.is_some(), Button::new("Restore..."));
        let mut chosen = None;
        Popup::menu(&restore).show(|ui| match files.names() {
            Ok(names) if names.is_empty() => {
                ui.label(RichText::new("No routing is saved yet.").color(theme::DIM));
            }
            Ok(names) => {
                ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                    for name in names {
                        if ui.selectable_label(false, &name).clicked() {
                            chosen = Some(name);
                            ui.close();
                        }
                    }
                });
            }
            Err(why) => {
                ui.label(RichText::new(why).color(theme::RECORD));
            }
        });
        if let Some(name) = chosen {
            match files.load(&name) {
                Ok(routes) => self.asking = Some((name, routes)),
                Err(why) => self.told = Some((false, why)),
            }
        }
        ui.add_space(8.0);
        let (colour, text) = match (&self.told, state.restoring) {
            (_, Some(done)) => (theme::LCD, format!("Restoring: {done} of {} rows confirmed", Row::COUNT)),
            (Some((true, text)), _) => (theme::PLAY, text.clone()),
            (Some((false, text)), _) => (theme::RECORD, text.clone()),
            (None, _) => (theme::DIM, "A lit switch sends the strip to the bus.".into()),
        };
        ui.label(RichText::new(text).color(colour));
    }

    /// The question before all switches are replaced.
    fn ask(&mut self, ui: &Ui, state: &State, desk: &dyn Desk) {
        let Some((name, routes)) = &self.asking else {
            return;
        };
        let mut yes = false;
        let frame = egui::Frame::window(ui.style()).inner_margin(20);
        let modal = Modal::new(egui::Id::unique("restore routing")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(380.0);
            ui.label(RichText::new(format!("Restore \"{name}\"?")).font(theme::text(18.0)));
            let text = if state.at_rest() {
                format!("This sets all 416 switches. The routing from now is saved as \"{BEFORE_RESTORE}\".")
            } else {
                "Stop the recorder first. All switches change only while it stands still.".into()
            };
            ui.label(RichText::new(text).color(theme::DIM));
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let text = RichText::new("Restore").color(theme::ON_LIT);
                yes = ui.add_enabled(state.at_rest(), Button::new(text).fill(theme::PLAY)).clicked();
                if ui.button("Cancel").clicked() {
                    ui.close();
                }
            });
        });
        let closed = modal.should_close();
        if yes {
            let routes = *routes;
            match self.start(routes, state, desk) {
                Ok(number) => (self.wanted, self.told) = (Some((number, routes)), None),
                Err(why) => self.told = Some((false, why)),
            }
        }
        if yes || closed {
            self.asking = None;
        }
    }

    /// Nothing is sent before the routing from now is safe on disk.
    fn start(&self, routes: Routes, state: &State, desk: &dyn Desk) -> Result<u64, String> {
        let now = state.routes().ok_or("The recorder has not reported its routing yet. Try again.")?;
        self.files.as_ref()?.save(BEFORE_RESTORE, &now, state.device)?;
        desk.send(Command::RestoreRoutes { routes }).map_err(|e| e.to_string())
    }
}

/// One row for each bus, with the strips in the mixer's order.
fn grid(ui: &mut Ui, state: &State, commands: &mut Vec<Command>) {
    let around = LABEL + GROUP_GAP + GAP * STRIPS as f32;
    let width = ((ui.available_width() - around) / STRIPS as f32).floor().clamp(28.0, 92.0);
    let height = ((ui.available_height() - HEAD) / BUSSES as f32 - GAP).floor().clamp(20.0, 38.0);
    ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        let size =
            vec2(LABEL + GROUP_GAP + (width + GAP) * STRIPS as f32, HEAD + (height + GAP) * BUSSES as f32);
        let (area, _) = ui.allocate_exact_size(size, Sense::hover());
        let left = |strip: Strip| {
            let gap = if matches!(strip, Strip::Input(_)) { GROUP_GAP } else { 0.0 };
            area.left() + LABEL + gap + (width + GAP) * strip.index() as f32
        };
        let top = |bus: u8| area.top() + HEAD + (height + GAP) * f32::from(bus);
        // The row and column under the pointer, to find the way in 416 switches.
        let pointer = ui.ctx().pointer_hover_pos().filter(|p| ui.clip_rect().contains(*p));
        let on_row = |bus| pointer.is_some_and(|p: Pos2| (top(bus)..top(bus) + height).contains(&p.y));
        let on_column =
            |strip| pointer.is_some_and(|p: Pos2| (left(strip)..left(strip) + width).contains(&p.x));
        let ink = |marked| if marked { theme::LCD } else { theme::DIM };
        for strip in Strip::all() {
            let at = pos2(left(strip) + width / 2.0, area.top() + HEAD / 2.0);
            let kind = if matches!(strip, Strip::Input(_)) { "IN" } else { "TR" };
            let text = format!("{kind} {}", &strip.to_string()[1..]);
            let font = theme::text(if width < 40.0 { 9.0 } else { 11.0 });
            ui.painter().text(at, Align2::CENTER_CENTER, text, font, ink(on_column(strip)));
        }
        for bus in 0..BUSSES as u8 {
            let at = pos2(area.left(), top(bus) + height / 2.0);
            let text = format!("BUS {}", bus + 1);
            ui.painter().text(at, Align2::LEFT_CENTER, text, theme::text(11.0), ink(on_row(bus)));
            for strip in Strip::all() {
                let param = Param::Route(bus);
                let rect = Rect::from_min_size(pos2(left(strip), top(bus)), vec2(width, height));
                let lit = Lit::from(state.strip(strip)[param]);
                let marked = on_row(bus) || on_column(strip);
                let name = format!("{} to bus {}", title(strip), bus + 1);
                if switch(ui, rect, strip, lit, marked, &name) {
                    commands.push(Command::Set { strip, param, value: u8::from(!lit.is_on()) });
                }
            }
        }
    });
}

fn switch(ui: &mut Ui, rect: Rect, strip: Strip, lit: Lit, marked: bool, name: &str) -> bool {
    let known = lit != Lit::Unknown;
    let sense = if known { Sense::click() } else { Sense::hover() };
    let response = ui.allocate_rect(rect, sense);
    response.widget_info(|| WidgetInfo::selected(egui::Role::Button, known, lit.is_on(), name));
    let plain = match (strip, marked) {
        (_, true) => theme::BUTTON,
        (Strip::Track(_), _) => theme::STRIP,
        (Strip::Input(_), _) => theme::STRIP_INPUT,
    };
    let painter = ui.painter();
    painter.rect_filled(rect, theme::ROUND, if response.hovered() { theme::BUTTON_HOVER } else { plain });
    let lamp = Rect::from_center_size(rect.center(), vec2((rect.width() - 8.0).min(34.0), 10.0));
    match lit {
        Lit::Unknown => {}
        Lit::Shown(true) => _ = painter.rect_filled(lamp, theme::ROUND, theme::PLAY),
        Lit::Shown(false) => _ = painter.rect_filled(lamp, theme::ROUND, theme::WELL),
        Lit::Sent(on) => {
            let ring = Stroke::new(1.5, if on { theme::PLAY } else { theme::FAINT });
            painter.rect_stroke(lamp, theme::ROUND, ring, egui::StrokeKind::Inside);
        }
    }
    widgets::focus_ring(ui, &response, rect);
    response.on_hover_text(name).clicked()
}
