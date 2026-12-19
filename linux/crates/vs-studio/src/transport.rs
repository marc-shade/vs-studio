//! The bar at the top: transport, position, song and connection.

use crate::{adjust::keys_are_free, theme, widgets};
use egui::{
    Align, Align2, Color32, Event, Frame, Key, Layout, Margin, Modal, Pos2, Rect, Response, RichText, Role,
    Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::time::Duration;
use vs_engine::{Command, Link, Motion, Record, State};
use vs_proto::Mmc;

const BUTTONS: [(Mmc, &str, Key); 7] = [
    (Mmc::LocateZero, "Return to zero", Key::Z),
    (Mmc::Rewind, "Rewind", Key::W),
    (Mmc::Forward, "Fast forward", Key::F),
    (Mmc::Stop, "Stop", Key::S),
    (Mmc::Play, "Play", Key::P),
    (Mmc::Record, "Record", Key::R),
    (Mmc::PunchOut, "Punch out", Key::O),
];

/// While the question before recording is open, the tracks are read this often,
/// in seconds: someone can arm another one on the recorder meanwhile.
const CHECK_EVERY: f64 = 1.0;

/// A bar narrower than this shows less.
const NARROW: f32 = 1120.0;

#[derive(Default)]
pub struct Transport {
    /// The question before recording is open. The tracks are read again at this
    /// time.
    asking: Option<f64>,
}

impl Transport {
    pub fn is_asking(&self) -> bool {
        self.asking.is_some()
    }

    /// `detail` is whether the panel with the selected strip is open.
    pub fn ui(&mut self, ui: &mut Ui, state: &State, detail: &mut bool) -> Vec<Command> {
        let mut commands = Vec::new();
        let online = state.link == Link::Online;
        let mut wanted = None;
        let narrow = ui.max_rect().width() < NARROW;
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (action, name, key) in BUTTONS {
                let hint = format!("{name} ({})", key.name());
                ui.add_enabled_ui(takes(state, action), |ui| {
                    if button(ui, action, name, lit(action, state)).on_hover_text(hint).clicked() {
                        wanted = Some(action);
                    }
                });
            }
            ui.add_space(12.0);
            display(ui, state, narrow);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                connection(ui, state, narrow);
                ui.add_space(8.0);
                let on = if online { widgets::Lit::from(state.meters_on) } else { widgets::Lit::Unknown };
                let name = "Meters from the recorder";
                if widgets::lamp(ui, vec2(72.0, 30.0), "METERS", name, on, theme::PLAY).clicked() {
                    commands.push(Command::Meters { on: !on.is_on() });
                }
                if crate::detail::fold(ui, *detail).clicked() {
                    *detail = !*detail;
                }
            });
        });
        if self.asking.is_none() && keys_are_free(ui.ctx()) {
            wanted = wanted.or_else(|| pressed(ui, state).filter(|action| takes(state, *action)));
        }
        match wanted {
            Some(Mmc::Record) => self.asking = Some(0.0),
            Some(action) => commands.push(Command::Transport { action, confirmed: false }),
            None => {}
        }
        self.ask(ui, state, &mut commands);
        commands
    }

    /// The question before recording, while it is open.
    fn ask(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        let Some(check_at) = self.asking else { return };
        if state.link != Link::Online {
            self.asking = None;
            return;
        }
        let now = ui.input(|i| i.time);
        if now >= check_at {
            commands.push(Command::ReadTracks);
            self.asking = Some(now + CHECK_EVERY);
        }
        ui.ctx().request_repaint_after(Duration::from_secs_f64(CHECK_EVERY));

        let tracks = state.armed();
        let armed: Vec<_> = (0..16).filter(|i| tracks & 1 << i != 0).map(|i| (i + 1).to_string()).collect();
        let mut yes = false;
        let frame = Frame::window(ui.style()).inner_margin(20);
        let modal = Modal::new(egui::Id::unique("record")).frame(frame).show(ui.ctx(), |ui| {
            ui.set_width(340.0);
            let heading = match &armed[..] {
                _ if !state.tracks_checked => "Checking the tracks".to_owned(),
                [] => "No track is armed".to_owned(),
                [one] => format!("Record on track {one}?"),
                [rest @ .., last] => format!("Record on tracks {} and {last}?", rest.join(", ")),
            };
            ui.label(RichText::new(heading).font(theme::text(18.0)));
            ui.label(
                RichText::new(if !state.tracks_checked {
                    "Reading from the recorder which tracks are armed."
                } else if armed.is_empty() {
                    "Arm the tracks you want to record on first."
                } else {
                    "This replaces what is there now, from the current position on."
                })
                .color(theme::DIM),
            );
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if state.tracks_checked && !armed.is_empty() {
                    let text = RichText::new("Start recording").color(theme::ON_LIT);
                    yes = ui.add(egui::Button::new(text).fill(theme::RECORD)).clicked();
                }
                let close =
                    ui.button(if state.tracks_checked && armed.is_empty() { "Close" } else { "Cancel" });
                if close.clicked() {
                    ui.close();
                }
            });
        });
        if yes {
            commands.push(Command::Record { tracks });
        }
        if yes || modal.should_close() {
            self.asking = None;
        }
    }
}

fn takes(state: &State, action: Mmc) -> bool {
    state.link == Link::Online || action == Mmc::Stop && state.takes_stop()
}

/// The transport key that went down. Holding it does not repeat it.
fn pressed(ui: &Ui, state: &State) -> Option<Mmc> {
    let moving = matches!(state.motion, Motion::Playing | Motion::Shuttling) || state.record.is_on();
    ui.input(|i| {
        i.events.iter().find_map(|event| match event {
            Event::Key { key: Key::Space, pressed: true, repeat: false, modifiers, .. }
                if modifiers.is_none() =>
            {
                Some(if moving { Mmc::Stop } else { Mmc::Play })
            }
            Event::Key { key, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none() => {
                BUTTONS.iter().find(|(.., k)| k == key).map(|(action, ..)| *action)
            }
            _ => None,
        })
    })
}

/// The light of a button, weaker until the recorder shows what it stands for.
fn lit(action: Mmc, state: &State) -> Option<Color32> {
    let shown = |colour: Color32, sure| if sure { colour } else { colour.gamma_multiply(0.55) };
    match (action, state.motion) {
        (Mmc::Record, _) if state.record.is_on() => {
            Some(shown(theme::RECORD, state.record == Record::Pressed))
        }
        (Mmc::Play, Motion::Playing) => Some(shown(theme::PLAY, state.motion_reported)),
        (Mmc::Stop, Motion::Stopped) => Some(shown(theme::DIM, state.motion_reported)),
        _ => None,
    }
}

/// What the transport does, as far as it is known.
fn motion(state: &State) -> &'static str {
    match (state.record, state.motion, state.motion_reported) {
        (Record::Sent, ..) => "Record sent",
        (Record::OutSent, ..) => "Punch out sent",
        (Record::StopSent, Motion::Playing, true) => "Still running",
        (Record::Pressed, Motion::Playing, _) => "Recording",
        (Record::Pressed, ..) => "REC pressed",
        (_, Motion::Unknown, _) => "",
        (_, Motion::Stopped, true) => "Stopped",
        (_, Motion::Stopped, false) => "Stop sent",
        (_, Motion::Playing, true) => "Playing",
        (_, Motion::Playing, false) => "Play sent",
        (_, Motion::Shuttling, _) => "Winding",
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

/// What the time says while the computer counts it.
pub const COUNTED: &str = "Position counted by this computer: the recorder gives none while it plays";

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

fn display(ui: &mut Ui, state: &State, narrow: bool) {
    let (width, size) = if narrow { (166.0, 25.0) } else { (212.0, 32.0) };
    let known = state.link == Link::Online;
    Frame::new().fill(theme::GLASS).corner_radius(4).inner_margin(Margin::symmetric(16, 8)).show(ui, |ui| {
        ui.set_height(44.0);
        ui.spacing_mut().item_spacing = vec2(24.0, 2.0);
        let text = if known { time(state) } else { "--:--:--".into() };
        ui.allocate_ui(vec2(width, 44.0), |ui| {
            ui.set_width(width);
            // The recorder gives no position while it plays.
            let counted = known && state.position_counted && state.timecode.is_none();
            let (colour, what) = match counted {
                true => (theme::LCD_DIM, COUNTED),
                false => (theme::LCD, "Position of the recorder"),
            };
            let label = egui::Label::new(RichText::new(text).font(theme::digits(size)).color(colour));
            let shown = ui.add(label.selectable(false)).on_hover_text(what);
            shown.widget_info(|| WidgetInfo::labeled(Role::Label, true, what));
        });
        ui.vertical(|ui| {
            // Leave room for the buttons and the connection on the right.
            let right = if narrow { 260.0 } else { 340.0 };
            ui.set_width((ui.available_width() - right).clamp(60.0, 170.0));
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            let song = state.song.as_deref().filter(|_| known).unwrap_or("--");
            ui.label(RichText::new(song).font(theme::text(16.0)).color(theme::LCD));
            let motion = if known { motion(state) } else { "" };
            ui.label(RichText::new(motion).font(theme::text(12.0)).color(theme::LCD_DIM));
        });
    });
}

fn connection(ui: &mut Ui, state: &State, narrow: bool) {
    let (colour, text) = match state.link {
        Link::Online => (theme::PLAY, format!("VS-1680, Device ID {}", state.device + 1)),
        Link::Connecting => (theme::MUTE, "Looking for the VS-1680".into()),
        Link::Silent => (theme::RECORD, "Not answering".into()),
        Link::Lost => (theme::RECORD, "Not connected".into()),
    };
    let shown =
        if narrow && state.link == Link::Online { format!("ID {}", state.device + 1) } else { text.clone() };
    let galley = ui.painter().layout_no_wrap(shown.clone(), theme::text(12.0), theme::DIM);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 16.0, 30.0), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &text));
    ui.painter().circle_filled(rect.left_center() + vec2(4.0, 0.0), 4.0, colour);
    ui.painter().text(
        rect.left_center() + vec2(14.0, 0.0),
        Align2::LEFT_CENTER,
        shown,
        theme::text(12.0),
        theme::DIM,
    );
    response.on_hover_text(text);
}
