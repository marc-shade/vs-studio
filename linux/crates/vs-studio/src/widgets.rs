//! Fader, pan knob, meter and lit button.

use crate::{
    adjust::{Range, adjust, let_go},
    theme,
};
use egui::{
    Align2, Color32, CornerRadius, Popup, Rect, Response, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, epaint::PathStroke, pos2, vec2,
};
use vs_engine::Value;
use vs_proto::{Param, meter_db};

pub const METER_TOP: u8 = 54;
const CAP: Vec2 = vec2(26.0, 34.0);

pub fn focus_ring(ui: &Ui, response: &Response, rect: Rect) {
    if response.has_focus() {
        ui.painter().rect_stroke(rect, theme::ROUND, Stroke::new(1.5, theme::LCD), StrokeKind::Inside);
    }
}

/// Meter reading shown as a bar that falls slowly, and the highest recent level.
#[derive(Clone, Copy, Default)]
pub struct Ballistics {
    bar: f32,
    peak: f32,
    peak_age: f32,
}

impl Ballistics {
    /// Moves on by `dt` seconds. Returns true while something still moves.
    pub fn advance(&mut self, level: Option<u8>, dt: f32) -> bool {
        const FALL: f32 = 60.0; // codes a second
        const HOLD: f32 = 1.5; // seconds
        let before = (self.bar, self.peak);
        let level = f32::from(level.unwrap_or(0));
        self.bar = level.max(self.bar - FALL * dt);
        self.peak_age += dt;
        if self.bar >= self.peak {
            self.peak = self.bar;
            self.peak_age = 0.0;
        } else if self.peak_age > HOLD {
            self.peak = self.bar.max(self.peak - FALL * dt);
        }
        before != (self.bar, self.peak) || self.peak > self.bar
    }

    pub fn bar(&self) -> f32 {
        self.bar
    }

    pub fn peak(&self) -> f32 {
        self.peak
    }
}

/// Height of a meter code in a meter, from the bottom. One code is one step of
/// the recorder's own scale, which is finer near full level.
fn meter_y(rect: Rect, code: f32) -> f32 {
    rect.bottom() - rect.height() * code / f32::from(METER_TOP)
}

pub fn meter(ui: &Ui, rect: Rect, reading: Option<Ballistics>) {
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(1), theme::WELL);
    let Some(reading) = reading else { return };
    let mut low = 0.0;
    // One block for each colour, lowest first.
    for high in [39.0, 53.0, f32::from(METER_TOP)] {
        let top = reading.bar.min(high);
        if top > low {
            let block = Rect::from_min_max(
                pos2(rect.left(), meter_y(rect, top)),
                pos2(rect.right(), meter_y(rect, low)),
            );
            painter.rect_filled(block, CornerRadius::ZERO, theme::meter(high as u8));
        }
        low = high;
    }
    if reading.peak > 0.5 {
        let y = meter_y(rect, reading.peak);
        let colour = theme::meter(reading.peak.round() as u8);
        painter.hline(rect.x_range(), y, Stroke::new(2.0, colour));
    }
}

/// A fader beside its meter. Returns a new level.
pub fn fader(ui: &mut Ui, size: Vec2, name: &str, value: Value, reading: Option<Ballistics>) -> Option<u8> {
    let sense = if value.get().is_some() { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let known = value.get();
    response.widget_info(|| WidgetInfo::slider(known.is_some(), known.unwrap_or(0).into(), name));
    let meter_rect = Rect::from_min_max(pos2(rect.right() - 9.0, rect.top()), rect.max);
    let lane = Rect::from_min_max(rect.min, pos2(meter_rect.left() - 4.0, rect.bottom()));
    let travel = lane.height() - CAP.y;
    let mut changed = None;
    if let Some(value) = known {
        changed = adjust(ui, &response, &Range { low: 0, high: 127, home: 100, travel }, value);
    } else {
        let_go(ui, &response);
    }
    meter(ui, meter_rect, reading);

    let y = |level: u8| lane.bottom() - CAP.y / 2.0 - travel * f32::from(level) / 127.0;
    let painter = ui.painter();
    let slot = Rect::from_center_size(lane.center(), vec2(4.0, travel + 8.0));
    painter.rect_filled(slot, CornerRadius::same(2), theme::WELL);
    // The three positions whose level the manual gives: off, 0 dB and +6 dB.
    for (level, colour) in [(0, theme::LINE), (100, theme::DIM), (127, theme::LINE)] {
        for x in [lane.left()..=lane.left() + 5.0, lane.right() - 5.0..=lane.right()] {
            painter.hline(x, y(level), Stroke::new(1.0, colour));
        }
    }
    if let Some(level) = changed.or(known) {
        let cap = Rect::from_center_size(pos2(lane.center().x, y(level)), CAP);
        let active = response.dragged() || response.hovered();
        let fill = if active { Color32::from_gray(0xD8) } else { Color32::from_gray(0xB4) };
        painter.rect_filled(cap.expand(1.0), CornerRadius::same(4), theme::WELL);
        painter.rect_filled(cap, theme::ROUND, fill);
        for offset in [-10.0, 10.0] {
            let groove = cap.shrink2(vec2(4.0, 0.0)).x_range();
            painter.hline(groove, cap.center().y + offset, Stroke::new(1.0, Color32::from_gray(0x80)));
        }
        painter.hline(cap.x_range(), cap.center().y, Stroke::new(2.0, theme::WELL));
        focus_ring(ui, &response, cap.expand(2.0));
    }
    response.on_hover_text(format!("{name}\nDouble-click for 0 dB. Hold Shift to move slowly."));
    changed
}

/// A knob for one setting of a strip.
pub struct Dial<'a> {
    /// For the tooltip and for screen readers.
    pub name: &'a str,
    /// Written above the knob, unless empty.
    pub caption: &'a str,
    pub param: Param,
    /// Value for a double-click. The lit arc starts there too.
    pub home: u8,
}

pub fn pan(ui: &mut Ui, width: f32, name: &str, value: Value) -> Option<u8> {
    knob(ui, width, &Dial { name, caption: "", param: Param::Pan, home: 64 }, value)
}

pub fn knob(ui: &mut Ui, width: f32, dial: &Dial<'_>, value: Value) -> Option<u8> {
    let known = value.get();
    let name = dial.name;
    let (low, high) = dial.param.range().into_inner();
    let caption = if dial.caption.is_empty() { 0.0 } else { 14.0 };
    let sense = if known.is_some() { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, 46.0 + caption), sense);
    let text = |v| dial.param.text(v);
    response.widget_info(|| {
        let mut info = WidgetInfo::slider(known.is_some(), known.unwrap_or(0).into(), name);
        info.current_text_value = known.map(text);
        info
    });
    let changed = match known {
        Some(value) => adjust(ui, &response, &Range { low, high, home: dial.home, travel: 160.0 }, value),
        None => {
            let_go(ui, &response);
            None
        }
    };
    let shown = changed.or(known);
    let painter = ui.painter();
    if !dial.caption.is_empty() {
        painter.text(rect.center_top(), Align2::CENTER_TOP, dial.caption, theme::text(10.0), theme::DIM);
    }
    let centre = pos2(rect.center().x, rect.top() + caption + 16.0);
    // From seven o'clock over the top to five o'clock.
    let angle = |v: u8| (f32::from(v - low) / f32::from(high - low) * 2.0 - 1.0) * 2.4;
    let point = |angle: f32, radius: f32| centre + radius * vec2(angle.sin(), -angle.cos());
    let arc = |from: f32, to: f32, colour| {
        let points = (0..=20).map(|i| point(from + (to - from) * i as f32 / 20.0, 14.0)).collect();
        Shape::line(points, PathStroke::new(2.5, colour))
    };
    painter.add(arc(angle(low), angle(high), theme::WELL));
    let lit = response.hovered() || response.dragged();
    painter.circle_filled(centre, 10.0, if lit { theme::BUTTON_HOVER } else { theme::BUTTON });
    if let Some(value) = shown {
        let turn = angle(value.clamp(low, high));
        painter.add(arc(angle(dial.home), turn, theme::LCD));
        painter.line_segment([point(turn, 4.0), point(turn, 10.0)], Stroke::new(2.0, theme::TEXT));
    }
    let label = shown.map_or("--".into(), |v| text(v).trim_end_matches(" dB").to_owned());
    let colour = readout_colour(value);
    painter.text(rect.center_bottom(), Align2::CENTER_BOTTOM, label, theme::digits(11.0), colour);
    focus_ring(ui, &response, rect);
    let home = text(dial.home);
    response.on_hover_text(format!("{name}\nDouble-click for {home}. Hold Shift to move slowly."));
    changed
}

/// A button that shows one of several values and opens a menu with all of them.
pub fn choice(
    ui: &mut Ui,
    size: Vec2,
    name: &str,
    text: &str,
    param: Param,
    value: Value,
    colour: Color32,
) -> Option<u8> {
    let name = format!("{name}: {text}");
    let response = lamp(ui, size, text, &name, Lit::from(value), colour);
    let mut chosen = None;
    Popup::menu(&response).show(|ui| {
        for option in param.range() {
            if ui.selectable_label(value.get() == Some(option), param.text(option)).clicked() {
                chosen = Some(option).filter(|v| value.get() != Some(*v));
                ui.close();
            }
        }
    });
    chosen
}

/// Values we sent and the recorder has not confirmed yet are dimmer.
pub fn readout_colour(value: Value) -> Color32 {
    match value {
        Value::Unknown => theme::FAINT,
        Value::Sent(_) => theme::DIM,
        Value::Reported(_) => theme::TEXT,
    }
}

/// What a lamp shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lit {
    Unknown,
    /// Asked for, and not confirmed by the recorder.
    Sent(bool),
    Shown(bool),
}

impl Lit {
    pub const fn is_on(self) -> bool {
        matches!(self, Self::Sent(true) | Self::Shown(true))
    }

    /// A value whose meaning takes a test.
    pub fn when(value: Value, on: impl Fn(u8) -> bool) -> Self {
        match value {
            Value::Unknown => Self::Unknown,
            Value::Sent(v) => Self::Sent(on(v)),
            Value::Reported(v) => Self::Shown(on(v)),
        }
    }

    /// Lit when either is, and no surer than the less sure one.
    pub fn or(self, other: Self) -> Self {
        let on = self.is_on() || other.is_on();
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Shown(_), Self::Shown(_)) => Self::Shown(on),
            _ => Self::Sent(on),
        }
    }
}

impl From<Value> for Lit {
    fn from(value: Value) -> Self {
        Self::when(value, |v| v != 0)
    }
}

/// A push button with a lamp.
pub fn lamp(ui: &mut Ui, size: Vec2, text: &str, name: &str, lit: Lit, colour: Color32) -> Response {
    let known = lit != Lit::Unknown;
    let sense = if known { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    response.widget_info(|| WidgetInfo::selected(Role::Button, known, lit.is_on(), name));
    let (fill, ink) = match lit {
        Lit::Unknown => (theme::WELL, theme::FAINT),
        Lit::Shown(true) => (colour, theme::ON_LIT),
        Lit::Sent(true) => (theme::WELL, colour),
        _ if response.hovered() => (theme::BUTTON_HOVER, theme::TEXT),
        Lit::Shown(false) => (theme::BUTTON, theme::DIM),
        Lit::Sent(false) => (theme::WELL, theme::DIM),
    };
    ui.painter().rect_filled(rect, theme::ROUND, fill);
    if let Lit::Sent(on) = lit {
        let ring = Stroke::new(1.0, if on { colour } else { theme::LINE });
        ui.painter().rect_stroke(rect, theme::ROUND, ring, StrokeKind::Inside);
    }
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, theme::text(11.0), ink);
    focus_ring(ui, &response, rect);
    response.on_hover_text(name)
}

/// Marks on the side of the meters, for the levels worth reading.
pub fn meter_scale(ui: &Ui, rect: Rect) {
    for wanted in [0.0, -4.0, -10.0, -20.0, -30.0, -40.0] {
        let code = (1..=METER_TOP).find(|c| meter_db(*c).is_some_and(|db| db >= wanted));
        let Some(code) = code else { continue };
        ui.painter().text(
            pos2(rect.right(), meter_y(rect, code.into())),
            Align2::RIGHT_CENTER,
            format!("{wanted}"),
            theme::digits(10.0),
            theme::FAINT,
        );
    }
}
