//! Changing a value by dragging, wheel, keyboard or screen reader.

use egui::{
    Event, EventFilter, Id, Key, Modifiers, MouseWheelUnit, PointerButton, Popup, Response, Ui,
    accesskit::{Action, ActionData},
};

pub struct Range {
    pub low: i16,
    pub high: i16,
    /// Value for a double-click.
    pub home: Option<i16>,
    /// Pointer travel over the whole range, in points.
    pub travel: f32,
}

#[derive(Clone, Copy)]
struct Grab {
    value: f32,
    last: i16,
}

/// Points a touchpad scrolls for one step.
const SCROLL_STEP: f32 = 12.0;
/// How much slower a drag is with Shift held.
const FINE: f32 = 0.25;

/// Marks that a fader or knob has the keyboard, so letters and Space still
/// reach the transport.
fn focus_mark() -> Id {
    Id::unique("adjustable has focus")
}

/// True when no button, menu or question wants the keyboard.
pub fn keys_are_free(ctx: &egui::Context) -> bool {
    if Popup::is_any_open(ctx) || ctx.memory(|m| m.top_modal_layer().is_some()) {
        return false;
    }
    match ctx.memory(|m| m.focused()) {
        None => true,
        Some(id) => ctx.data(|d| d.get_temp::<Id>(focus_mark())) == Some(id),
    }
}

/// How often a key went down with exactly these modifiers, repeats included.
pub fn presses(ui: &Ui, wanted: Key, with: Modifiers) -> i32 {
    let is = |event: &&Event| {
        matches!(event, Event::Key { key, pressed: true, modifiers, .. }
            if *key == wanted && modifiers.matches_exact(with))
    };
    ui.input(|i| i.events.iter().filter(is).count() as i32)
}

/// Ends a drag whose value is not known any more. Only a new press moves it.
pub fn let_go(ui: &Ui, response: &Response) {
    ui.data_mut(|d| d.remove::<Grab>(response.id));
}

/// Returns the new value, or `None` if nothing changed.
pub fn adjust(ui: &Ui, response: &Response, range: &Range, value: i16) -> Option<i16> {
    let id = response.id;
    let clamp = |v: f32| v.clamp(range.low.into(), range.high.into());
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_min_numeric_value(range.low.into());
        node.set_max_numeric_value(range.high.into());
        node.set_numeric_value_step(1.0);
        for action in [Action::SetValue, Action::Increment, Action::Decrement] {
            node.add_action(action);
        }
    });
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    if response.double_clicked() {
        return range.home.filter(|home| *home != value);
    }
    if response.dragged_by(PointerButton::Primary) {
        let started = response.drag_started();
        // The pointer already moved a little before egui calls it a drag.
        let moved =
            if started { response.total_drag_delta().unwrap_or_default() } else { response.drag_delta() };
        let fine = if ui.input(|i| i.modifiers.shift) { FINE } else { 1.0 };
        let held = if started {
            Some(Grab { value: value.into(), last: value })
        } else {
            ui.data(|d| d.get_temp::<Grab>(id))
        };
        let mut grab = held?;
        let span = f32::from(range.high - range.low);
        grab.value = clamp(grab.value - moved.y * fine * span / range.travel);
        let next = grab.value.round() as i16;
        let changed = next != grab.last;
        grab.last = next;
        ui.data_mut(|d| d.insert_temp(id, grab));
        return changed.then_some(next);
    }

    let mut steps = 0.0;
    if response.contains_pointer() {
        steps += wheel(ui, id);
    }
    if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(focus_mark(), id));
        // Left and right choose the strip instead of moving the focus.
        let filter = EventFilter { vertical_arrows: true, horizontal_arrows: true, ..EventFilter::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
        for (key, size) in
            [(Key::ArrowUp, 1.0), (Key::ArrowDown, -1.0), (Key::PageUp, 10.0), (Key::PageDown, -10.0)]
        {
            steps += size * ui.input(|i| i.num_presses(key)) as f32;
        }
    }
    let asked = |action| ui.input(|i| i.num_accesskit_action_requests(id, action)) as f32;
    steps += asked(Action::Increment) - asked(Action::Decrement);
    let named = ui.input(|i| {
        let data = |request: &egui::accesskit::ActionRequest| match request.data {
            Some(ActionData::NumericValue(value)) => Some(value as f32),
            _ => None,
        };
        i.accesskit_action_requests(id, Action::SetValue).filter_map(data).last()
    });
    // A value outside the range stays until someone moves the control.
    if steps == 0.0 && named.is_none() {
        return None;
    }
    let target = named.unwrap_or(value.into());
    Some(clamp((target + steps).round()) as i16).filter(|next| *next != value)
}

/// Whole steps turned on the wheel. A touchpad adds up until it makes one.
pub fn wheel(ui: &Ui, id: Id) -> f32 {
    let id = id.with("wheel");
    let mut total = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    ui.input(|i| {
        for event in &i.events {
            if let Event::MouseWheel { unit, delta, modifiers, .. } = event {
                // With Shift or sideways it scrolls the desk.
                if modifiers.any() || delta.x.abs() > delta.y.abs() {
                    continue;
                }
                total += match unit {
                    MouseWheelUnit::Point => delta.y / SCROLL_STEP,
                    MouseWheelUnit::Line | MouseWheelUnit::Page => delta.y,
                };
            }
        }
    });
    let steps = total.trunc();
    ui.data_mut(|d| d.insert_temp(id, total - steps));
    steps
}
