//! The bar at the top: transport, position, song and connection.

use crate::{adjust::keys_are_free, theme, widgets};
use egui::{
    Align, Align2, Color32, Frame, Key, Layout, Margin, Modal, Pos2, Rect, Response, RichText, Role, Sense,
    Shape, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use vs_engine::{Command, Link, Motion, State};
use vs_proto::{Mmc, Strip, TrackStatus};

const BUTTONS: [(Mmc, &str, Key); 7] = [
    (Mmc::LocateZero, "Return to zero", Key::Z),
    (Mmc::Rewind, "Rewind", Key::W),
    (Mmc::Forward, "Fast forward", Key::F),
    (Mmc::Stop, "Stop", Key::S),
    (Mmc::Play, "Play", Key::P),
    (Mmc::Record, "Record", Key::R),
    (Mmc::PunchOut, "Punch out", Key::O),
];

#[derive(Default)]
pub struct Transport {
    /// The question before recording is open.
    asking: bool,
}

impl Transport {
    pub fn ui(&mut self, ui: &mut Ui, state: &State) -> Vec<Command> {
        let mut commands = Vec::new();
        let online = state.link == Link::Online;
        let mut wanted = None;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_enabled_ui(online, |ui| {
                for (action, name, key) in BUTTONS {
                    let hint = format!("{name} ({})", key.name());
                    if button(ui, action, name, lit(action, state.motion)).on_hover_text(hint).clicked() {
                        wanted = Some(action);
                    }
                }
            });
            ui.add_space(12.0);
            display(ui, state);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                connection(ui, state);
                ui.add_space(8.0);
                let on = state.meters_on.get().map(|v| v != 0).filter(|_| online);
                let name = "Meters from the recorder";
                if widgets::lamp(ui, vec2(72.0, 30.0), "METERS", name, on, theme::PLAY).clicked() {
                    commands.push(Command::Meters { on: on != Some(true) });
                }
            });
        });
        if online && !self.asking && keys_are_free(ui.ctx()) {
            wanted = wanted.or_else(|| pressed(ui, state.motion));
        }
        match wanted {
            Some(Mmc::Record) => self.asking = true,
            Some(action) => commands.push(Command::Transport { action, confirmed: false }),
            None => {}
        }
        if self.asking && self.ask(ui, state) {
            commands.push(Command::Transport { action: Mmc::Record, confirmed: true });
        }
        commands
    }

    /// The question before recording. True when the answer is yes.
    fn ask(&mut self, ui: &Ui, state: &State) -> bool {
        let armed: Vec<_> = Strip::all()
            .filter(|s| state.strip(*s).track_status() == Some(TrackStatus::Arm))
            .map(|s| s.to_string()[1..].to_owned())
            .collect();
        let mut yes = false;
        let frame = Frame::window(ui.style()).inner_margin(20);
        let modal = Modal::new(egui::Id::unique("record")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(340.0);
            let heading = match &armed[..] {
                [] => "No track is armed".to_owned(),
                [one] => format!("Record on track {one}?"),
                [rest @ .., last] => format!("Record on tracks {} and {last}?", rest.join(", ")),
            };
            ui.label(RichText::new(heading).font(theme::text(18.0)));
            ui.label(
                RichText::new(if armed.is_empty() {
                    "Arm the tracks you want to record on first."
                } else {
                    "This replaces what is there now, from the current position on."
                })
                .color(theme::DIM),
            );
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !armed.is_empty() {
                    let text = RichText::new("Start recording").color(theme::ON_LIT);
                    yes = ui.add(egui::Button::new(text).fill(theme::RECORD)).clicked();
                }
                let close = ui.button(if armed.is_empty() { "Close" } else { "Cancel" });
                if close.clicked() {
                    ui.close();
                }
            });
        });
        if yes || modal.should_close() || state.link != Link::Online {
            self.asking = false;
        }
        yes && state.link == Link::Online
    }
}

fn pressed(ui: &Ui, motion: Motion) -> Option<Mmc> {
    ui.input(|i| {
        if i.modifiers.any() {
            return None;
        }
        if i.key_pressed(Key::Space) {
            let moving = matches!(motion, Motion::Playing | Motion::Recording | Motion::Shuttling);
            return Some(if moving { Mmc::Stop } else { Mmc::Play });
        }
        BUTTONS.iter().find(|(.., key)| i.key_pressed(*key)).map(|(action, ..)| *action)
    })
}

fn lit(action: Mmc, motion: Motion) -> Option<Color32> {
    match (action, motion) {
        (Mmc::Play, Motion::Playing | Motion::Recording) => Some(theme::PLAY),
        (Mmc::Record, Motion::Recording) => Some(theme::RECORD),
        (Mmc::Stop, Motion::Stopped) => Some(theme::DIM),
        _ => None,
    }
}

fn button(ui: &mut Ui, action: Mmc, name: &str, lit: Option<Color32>) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), lit.is_some(), name));
    let fill = if response.hovered() { theme::BUTTON_HOVER } else { theme::BUTTON };
    let painter = ui.painter();
    painter.rect_filled(rect, theme::ROUND, fill);
    if response.has_focus() {
        let ring = Stroke::new(1.5, theme::LCD);
        painter.rect_stroke(rect, theme::ROUND, ring, egui::StrokeKind::Inside);
    }
    let ink = lit.unwrap_or(match action {
        Mmc::Record => theme::RECORD.gamma_multiply(0.75),
        _ => theme::TEXT,
    });
    icon(painter, rect.center(), action, ink);
    if let Some(colour) = lit {
        let bar = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 3.0), rect.max);
        painter.rect_filled(bar, theme::ROUND, colour);
    }
    response
}

fn icon(painter: &egui::Painter, centre: Pos2, action: Mmc, ink: Color32) {
    let at = |x: f32, y: f32| centre + Vec2::new(x, y);
    let triangle = |x: f32, way: f32| {
        Shape::convex_polygon(vec![at(x, -7.0), at(x + 10.0 * way, 0.0), at(x, 7.0)], ink, Stroke::NONE)
    };
    let bar = |x: f32| Shape::rect_filled(Rect::from_center_size(at(x, 0.0), vec2(2.5, 14.0)), 0.0, ink);
    match action {
        Mmc::Play => {
            painter.add(Shape::convex_polygon(
                vec![at(-6.0, -9.0), at(9.0, 0.0), at(-6.0, 9.0)],
                ink,
                Stroke::NONE,
            ));
        }
        Mmc::Rewind => painter.extend([triangle(0.0, -1.0), triangle(10.0, -1.0)]),
        Mmc::Forward => painter.extend([triangle(0.0, 1.0), triangle(-10.0, 1.0)]),
        Mmc::LocateZero => painter.extend([triangle(6.0, -1.0), bar(-6.0)]),
        Mmc::Stop => {
            painter.rect_filled(Rect::from_center_size(centre, Vec2::splat(14.0)), 1.0, ink);
        }
        Mmc::Record => {
            painter.circle_filled(centre, 8.0, ink);
        }
        Mmc::PunchOut => {
            painter.circle_stroke(at(-4.0, 0.0), 6.0, Stroke::new(2.0, ink));
            painter.add(bar(8.0));
        }
        Mmc::Recall(_) | Mmc::Store(_) => {}
    }
}

pub fn time(state: &State) -> String {
    match (state.timecode, state.position) {
        (Some(time), _) => time.to_string(),
        (None, Some(position)) => {
            let tenths = (position.seconds() * 10.0) as u64;
            let (hours, minutes) = (tenths / 36_000, tenths / 600 % 60);
            format!("{hours:02}:{minutes:02}:{:02}.{}", tenths / 10 % 60, tenths % 10)
        }
        (None, None) => "--:--:--".into(),
    }
}

fn display(ui: &mut Ui, state: &State) {
    let known = state.link == Link::Online;
    Frame::new().fill(theme::GLASS).corner_radius(4).inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
        ui.set_height(44.0);
        ui.spacing_mut().item_spacing = vec2(24.0, 2.0);
        let text = if known { time(state) } else { "--:--:--".into() };
        ui.allocate_ui(vec2(212.0, 44.0), |ui| {
            ui.set_width(212.0);
            let label = egui::Label::new(RichText::new(text).font(theme::digits(32.0)).color(theme::LCD));
            ui.add(label.selectable(false)).on_hover_text("Position of the recorder");
        });
        ui.vertical(|ui| {
            // Leave room for the meters button and the connection.
            ui.set_width((ui.available_width() - 260.0).clamp(90.0, 170.0));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let song = state.song.as_deref().filter(|_| known).unwrap_or("--");
            ui.label(RichText::new(song).font(theme::text(16.0)).color(theme::LCD));
            let motion = match state.motion {
                _ if !known => "",
                Motion::Unknown => "",
                Motion::Stopped => "Stopped",
                Motion::Playing => "Playing",
                Motion::Recording => "Recording",
                Motion::Shuttling => "Winding",
            };
            ui.label(RichText::new(motion).font(theme::text(12.0)).color(theme::LCD_DIM));
        });
    });
}

fn connection(ui: &mut Ui, state: &State) {
    let (colour, text) = match state.link {
        Link::Online => (theme::PLAY, format!("VS-1680, Device ID {}", state.device + 1)),
        Link::Connecting => (theme::MUTE, "Looking for the VS-1680".into()),
        Link::Silent => (theme::RECORD, "Not answering".into()),
        Link::Lost => (theme::RECORD, "Not connected".into()),
    };
    let galley = ui.painter().layout_no_wrap(text.clone(), theme::text(12.0), theme::DIM);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 30.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    ui.painter().circle_filled(rect.left_center() + vec2(4.0, 0.0), 4.0, colour);
    ui.painter().text(
        rect.left_center() + vec2(14.0, 0.0),
        Align2::LEFT_CENTER,
        text,
        theme::text(12.0),
        theme::DIM,
    );
}
