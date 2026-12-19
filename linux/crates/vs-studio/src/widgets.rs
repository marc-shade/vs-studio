//! Fader, pan knob, meter and lit button.

use crate::{
    adjust::{Range, adjust, let_go},
    theme,
};
use egui::{
    Align, Align2, Button, Color32, CornerRadius, Frame, Layout, Margin, Modal, Popup, Pos2, Rect, Response,
    RichText, Role, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, WidgetInfo, epaint::PathStroke, pos2,
    text::LayoutJob, vec2,
};
use vs_engine::{State, Value};
use vs_proto::{Param, Strip, meter_db};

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
/// `waiting` is where the fader of the mixer stands that has not taken over yet.
pub fn fader(
    ui: &mut Ui,
    size: Vec2,
    name: &str,
    value: Value,
    waiting: Option<u8>,
    reading: Option<Ballistics>,
) -> Option<u8> {
    let sense = if value.get().is_some() { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let known = value.get();
    response.widget_info(|| WidgetInfo::slider(known.is_some(), known.unwrap_or(0).into(), name));
    let meter_rect = Rect::from_min_max(pos2(rect.right() - 9.0, rect.top()), rect.max);
    let lane = Rect::from_min_max(rect.min, pos2(meter_rect.left() - 4.0, rect.bottom()));
    let travel = lane.height() - CAP.y;
    let mut changed = None;
    if let Some(value) = known {
        let range = Range { low: 0, high: 127, home: Some(100), travel };
        changed = adjust(ui, &response, &range, value.into()).map(|v| v as u8);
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
        if let Some(at) = waiting {
            let place = Rect::from_center_size(pos2(lane.center().x, y(at)), CAP);
            ui.painter().rect_stroke(place, theme::ROUND, Stroke::new(1.5, theme::HAND), StrokeKind::Inside);
            let up = if at < level { -1.0 } else { 1.0 };
            arrow(ui, place.center(), vec2(0.0, up));
            waits(ui, place, name, at.into(), level.into(), if at < level { "up" } else { "down" });
        }
    }
    response.on_hover_text(format!("{name}\nDouble-click for 0 dB. Hold Shift to move slowly."));
    changed
}

/// Which way a control of the mixer has to go to take over.
fn arrow(ui: &Ui, at: Pos2, way: Vec2) {
    let (tip, side) = (at + way * 5.0, way.rot90() * 5.0);
    let points = vec![tip, at - way * 3.0 + side, at - way * 3.0 - side];
    ui.painter().add(Shape::convex_polygon(points, theme::HAND, Stroke::NONE));
}

/// Says the same in words, for the pointer and for screen readers.
fn waits(ui: &Ui, place: Rect, name: &str, at: i16, to: i16, way: &str) {
    let label = format!("The mixer's control for {name} is at {at}. It takes over at {to}: {way}.");
    let response = ui.interact(place, ui.scope_id().with((name, "waits")), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, &label));
    response.on_hover_text(label);
}

/// What a knob turns.
pub struct Dial<'a> {
    /// For the tooltip and for screen readers.
    pub name: &'a str,
    /// Written above the knob, in this height.
    pub caption: &'a str,
    pub caption_height: f32,
    pub low: i16,
    pub high: i16,
    /// Value for a double-click, when one is known to be neutral. The lit arc
    /// starts there too, or else at zero.
    pub home: Option<i16>,
    pub text: &'a dyn Fn(i16) -> String,
    /// Where the mixer's knob stands that has not taken over yet.
    pub waiting: Option<u8>,
}

/// Height of a knob without its caption.
pub const KNOB_HEIGHT: f32 = 46.0;

/// One setting of a strip, for a knob.
pub struct Setting {
    pub param: Param,
    pub value: Value,
    /// The value for a double-click.
    pub home: u8,
    /// Where the mixer's knob stands that has not taken over yet.
    pub waiting: Option<u8>,
}

impl Setting {
    pub fn of(state: &State, strip: Strip, param: Param, home: u8) -> Self {
        Self { param, value: state.strip(strip)[param], home, waiting: state.waiting(strip, param) }
    }
}

pub fn strip_knob(ui: &mut Ui, width: f32, name: &str, caption: &str, setting: &Setting) -> Option<u8> {
    let param = setting.param;
    let (low, high) = param.range().into_inner();
    let dial = Dial {
        name,
        caption,
        caption_height: if caption.is_empty() { 0.0 } else { 14.0 },
        low: low.into(),
        high: high.into(),
        home: Some(setting.home.into()),
        text: &|v| param.text(v as u8),
        waiting: setting.waiting,
    };
    knob(ui, width, &dial, setting.value.map(i16::from)).map(|v| v as u8)
}

/// Small text in the middle of a place, in as many lines as fit there.
pub fn caption(ui: &Ui, rect: Rect, text: &str) {
    let mut job = LayoutJob::simple(text.to_owned(), theme::text(10.0), theme::DIM, rect.width());
    job.halign = Align::Center;
    job.wrap.max_rows = (rect.height() / 12.0) as usize;
    let galley = ui.painter().layout_job(job);
    let top = rect.bottom() - 2.0 - galley.size().y;
    ui.painter().galley(pos2(rect.center().x, top.max(rect.top())), galley, theme::DIM);
}

pub fn knob(ui: &mut Ui, width: f32, dial: &Dial<'_>, value: Value<i16>) -> Option<i16> {
    let known = value.get();
    let name = dial.name;
    let (low, high) = (dial.low, dial.high);
    let above = dial.caption_height;
    let sense = if known.is_some() { Sense::click_and_drag() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(vec2(width, KNOB_HEIGHT + above), sense);
    let text = dial.text;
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
        caption(ui, Rect::from_min_size(rect.min, vec2(width, above)), dial.caption);
    }
    let centre = pos2(rect.center().x, rect.top() + above + 16.0);
    // From seven o'clock over the top to five o'clock.
    let angle =
        |v: i16| ((f32::from(v) - f32::from(low)) / (f32::from(high) - f32::from(low)) * 2.0 - 1.0) * 2.4;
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
        painter.add(arc(angle(dial.home.unwrap_or(0).clamp(low, high)), turn, theme::LCD));
        painter.line_segment([point(turn, 4.0), point(turn, 10.0)], Stroke::new(2.0, theme::TEXT));
        if let Some(at) = dial.waiting.map(i16::from) {
            let (from, on) = (angle(at), if at < value { 1.0 } else { -1.0 });
            arrow(ui, point(from, 14.0), on * vec2(from.cos(), from.sin()));
            let place = Rect::from_center_size(point(from, 14.0), Vec2::splat(10.0));
            waits(ui, place, name, at, value, if at < value { "right" } else { "left" });
        }
    }
    let label = shown.map_or("--".into(), |v| text(v).trim_end_matches(" dB").to_owned());
    let colour = readout_colour(value);
    painter.text(rect.center_bottom(), Align2::CENTER_BOTTOM, label, theme::digits(11.0), colour);
    focus_ring(ui, &response, rect);
    let home = dial.home.map_or(String::new(), |v| format!("Double-click for {}. ", text(v)));
    response.on_hover_text(format!("{name}\n{home}Hold Shift to move slowly."));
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
pub fn readout_colour<T>(value: Value<T>) -> Color32 {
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
    pub fn when<T>(value: Value<T>, on: impl Fn(T) -> bool) -> Self {
        match value {
            Value::Unknown => Self::Unknown,
            Value::Sent(v) => Self::Sent(on(v)),
            Value::Reported(v) => Self::Shown(on(v)),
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

/// A block of controls under a title, at least this high inside.
pub fn group(ui: &mut Ui, title: &str, width: f32, height: f32, add: impl FnOnce(&mut Ui)) {
    Frame::new().fill(theme::STRIP).inner_margin(Margin::symmetric(6, 5)).show(ui, |ui| {
        ui.set_width(width);
        ui.set_min_height(height);
        ui.vertical(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(width, 12.0), Sense::hover());
            let painter = ui.painter();
            painter.text(rect.left_center(), Align2::LEFT_CENTER, title, theme::text(10.0), theme::DIM);
            add(ui);
        });
    });
}

/// Asks before something is replaced. Returns the answer once there is one.
pub fn question(ui: &Ui, id: &str, title: &str, text: &str, yes: &str, possible: bool) -> Option<bool> {
    let frame = Frame::window(ui.style()).inner_margin(20);
    let mut agreed = false;
    let modal = Modal::new(egui::Id::unique(id)).frame(frame).show(ui.ctx(), |ui| {
        ui.set_width(380.0);
        ui.label(RichText::new(title).font(theme::text(18.0)));
        ui.label(RichText::new(text).color(theme::DIM));
        ui.add_space(12.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let text = RichText::new(yes).color(theme::ON_LIT);
            agreed = ui.add_enabled(possible, Button::new(text).fill(theme::PLAY)).clicked();
            if ui.button("Cancel").clicked() {
                ui.close();
            }
        });
    });
    (agreed || modal.should_close()).then_some(agreed)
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
