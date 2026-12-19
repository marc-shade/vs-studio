//! The audio on V-Tracks: its waveform and the recorder's edits.

use crate::{adjust::wheel, mixer::title, theme, widgets};
use egui::{
    Align2, Button, DragValue, Popup, Pos2, Rect, Response, RichText, Role, Sense, Stroke, TextEdit, Ui,
    WidgetInfo, pos2, vec2,
};
use std::collections::BTreeMap;
use vs_engine::{Command, EditStatus, Record, State, Wave};
use vs_proto::{
    AudioRead, Edit, FULL_SCALE, MAX_BLOCK, NAME_LEN, Param, Span, Strip, VTrack, parse_time, time_text,
};

/// Width of one point of the waveform.
const POINT: f32 = 2.0;
/// Most blocks in a point. All steps are powers of two, so that two points of
/// one step make a point of the next.
const MAX_STEP: u32 = 8192;
/// The quietest level with a height of its own, in dB below full level.
const FLOOR: f32 = 60.0;
const RULER: f32 = 20.0;
const LANE: f32 = 24.0;
/// A view has to stay this long before it is read, in seconds.
const PAUSE: f64 = 0.25;
/// A question is asked again after this, in seconds.
const AGAIN: f64 = 4.0;

/// Points that have arrived: by V-Track and step, then by number.
#[derive(Default)]
struct Peaks(BTreeMap<(VTrack, u32), BTreeMap<u32, u8>>);

impl Peaks {
    fn keep(&mut self, wave: &Wave) {
        let step = u32::from(wave.step);
        if !step.is_power_of_two() || !wave.start.is_multiple_of(step) {
            return; // Someone else asked for it.
        }
        let known = self.0.entry((wave.take, step)).or_default();
        known.extend((wave.start / step..).zip(wave.points.iter().copied()));
    }

    fn exact(&self, take: VTrack, step: u32, number: u32) -> Option<u8> {
        if let Some(peak) = self.0.get(&(take, step)).and_then(|known| known.get(&number)) {
            return Some(*peak);
        }
        if step == 1 || self.0.is_empty() {
            return None;
        }
        let half = |n| self.exact(take, step / 2, n);
        Some(half(number * 2)?.max(half(number * 2 + 1)?))
    }

    /// A rougher picture, until the exact one is there.
    fn rough(&self, take: VTrack, step: u32, number: u32) -> Option<u8> {
        let block = number * step;
        let steps = std::iter::successors(Some(step * 2), |s| Some(s * 2)).take_while(|s| *s <= MAX_STEP);
        steps.filter_map(|s| self.0.get(&(take, s))?.get(&(block / s))).next().copied()
    }
}

#[derive(Clone, Copy, PartialEq)]
struct View {
    /// A multiple of the step.
    start: u32,
    step: u32,
}

impl View {
    fn moved(self, start: f64) -> Self {
        let last = MAX_BLOCK - MAX_BLOCK % MAX_STEP - MAX_STEP;
        let start = start.clamp(0.0, last.into()) as u32;
        Self { start: start - start % self.step, ..self }
    }

    /// Finer for positive steps, with the block at `x` staying there.
    fn zoomed(self, steps: f32, x: f32) -> Self {
        let wanted = f64::from(self.step) * 2f64.powf(-f64::from(steps));
        let step = wanted.clamp(1.0, MAX_STEP.into()) as u32;
        let points = f64::from(x / POINT);
        let at = f64::from(self.start) + points * f64::from(self.step);
        Self { step, ..self }.moved(at - points * f64::from(step))
    }

    fn x(self, rect: Rect, block: u32) -> f32 {
        let blocks = f64::from(block) - f64::from(self.start);
        rect.left() + (blocks / f64::from(self.step)) as f32 * POINT
    }

    fn block(self, rect: Rect, x: f32) -> u32 {
        let blocks = f64::from((x - rect.left()) / POINT) * f64::from(self.step);
        (f64::from(self.start) + blocks).round().clamp(0.0, MAX_BLOCK.into()) as u32
    }
}

pub struct Audio {
    from: VTrack,
    to: VTrack,
    span: Span,
    /// Where copies go.
    at: u32,
    view: View,
    peaks: Peaks,
    /// When the view last changed.
    moved: f64,
    /// The last waveform asked for, and when.
    wanted: Option<(AudioRead, f64)>,
    /// When names and counts were asked for.
    asked: BTreeMap<VTrack, f64>,
    /// Names and counts are to be read again, also those that are known.
    again: bool,
    /// The recordings and the edits that the picture knows of.
    recordings: u64,
    edits: u64,
    /// The name as typed, and the one it was made from.
    name: String,
    named: Option<(VTrack, String)>,
    asking: Option<Edit>,
    epoch: u64,
    /// The last edit, to notice a new one or its end.
    edit: Option<(u64, EditStatus)>,
    /// Waveforms up to this command show the audio from before.
    stale: u64,
    /// The block where the pointer went down to mark a span.
    anchor: Option<u32>,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            from: VTrack::default(),
            to: VTrack::default(),
            span: Span::default(),
            at: 0,
            view: View { start: 0, step: 128 },
            peaks: Peaks::default(),
            moved: 0.0,
            wanted: None,
            asked: BTreeMap::new(),
            again: false,
            recordings: 0,
            edits: 0,
            name: String::new(),
            named: None,
            asking: None,
            epoch: 0,
            edit: None,
            stale: 0,
            anchor: None,
        }
    }
}

impl Audio {
    pub fn ui(&mut self, ui: &mut Ui, state: &State, online: bool) -> Vec<Command> {
        let mut commands = Vec::new();
        self.notice_changes(state);
        ui.add_enabled_ui(online, |ui| {
            self.tracks(ui, state);
            ui.add_space(4.0);
            let before = self.view;
            let room = (ui.available_height() - 84.0).max(RULER + LANE + 60.0);
            self.waveform(ui, state, room);
            if self.view != before {
                self.moved = ui.input(|i| i.time);
            }
            ui.add_space(4.0);
            self.times(ui, state);
            ui.add_space(2.0);
            self.tools(ui, state);
        });
        if online {
            self.read(ui, state, &mut commands);
        }
        self.ask(ui, state, &mut commands);
        commands
    }

    /// Left and right scroll by a quarter of what is in view.
    pub fn step(&mut self, by: isize) {
        self.view =
            self.view.moved(f64::from(self.view.start) + by as f64 * 200.0 * f64::from(self.view.step));
    }

    /// Drops what was read when it no longer shows the recorder's audio.
    fn notice_changes(&mut self, state: &State) {
        if state.epoch != self.epoch {
            let (recordings, edits) = (state.audio.recordings, state.audio.moved);
            *self = Self { epoch: state.epoch, recordings, edits, ..Self::default() };
        }
        // Also one that was made while another page was on view.
        let audio = (state.audio.recordings, state.audio.moved);
        if audio != (self.recordings, self.edits) {
            (self.recordings, self.edits) = audio;
            self.read_again(state);
            self.asked.clear();
            // What was marked for it is not there any more.
            self.asking = None;
        }
        let edit = state.audio.edit.as_ref();
        let now = edit.map(|open| (open.number, open.status));
        if now != self.edit {
            self.edit = now;
            if edit.is_some_and(|open| open.edit.moves_audio()) {
                self.read_again(state);
            }
            self.asked.clear();
        }
        if state.record != Record::Off {
            self.read_again(state);
            self.asking = None;
        } else if let Some(wave) = state.audio.wave.as_ref().filter(|w| w.number > self.stale) {
            self.peaks.keep(wave);
        }
        let name = state.audio.names.get(&self.from);
        if let Some(name) = name.filter(|name| self.named.as_ref() != Some(&(self.from, (*name).clone()))) {
            self.name.clone_from(name);
            self.named = Some((self.from, name.clone()));
        }
    }

    fn read_again(&mut self, state: &State) {
        self.peaks = Peaks::default();
        self.wanted = None;
        self.stale = state.audio.wave.as_ref().map_or(self.stale, |wave| wave.number);
    }

    /// Asks for what is in view and not known yet.
    fn read(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        let now = ui.input(|i| i.time);
        for take in [self.from, self.to] {
            let audio = &state.audio;
            let missing = self.again || !audio.names.contains_key(&take) || !audio.events.contains_key(&take);
            if missing && self.asked.get(&take).is_none_or(|at| now - at >= AGAIN) {
                self.asked.insert(take, now);
                commands.push(Command::Audio(AudioRead::Name { take }));
                commands.push(Command::Audio(AudioRead::Events { take }));
            }
        }
        self.again = false;
        if !state.at_rest() || state.audio.edit.as_ref().is_some_and(|edit| edit.is_open()) {
            return;
        }
        let soon = |seconds: f64| {
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(seconds.max(0.01)));
        };
        if now - self.moved < PAUSE {
            return soon(PAUSE - (now - self.moved));
        }
        let (take, View { start, step }) = (self.from, self.view);
        let points = (ui.max_rect().width() / POINT).ceil() as u32;
        let numbers = start / step..(start / step + points).min(MAX_BLOCK / step);
        let known = |number: &u32| self.peaks.exact(take, step, *number).is_some();
        let Some(first) = numbers.clone().find(|n| !known(n)) else {
            return;
        };
        let count = (first..numbers.end).take_while(|n| !known(n)).count() as u16;
        if let Some(wave) = &state.audio.wave {
            let asked =
                AudioRead::Wave { take: wave.take, start: wave.start, step: wave.step, points: wave.wanted };
            let ours = self.wanted.is_some_and(|(wanted, _)| wanted == asked);
            let end = wave.start / u32::from(wave.step).max(1) + u32::from(wave.wanted);
            let coming = (wave.take, u32::from(wave.step)) == (take, step)
                && (wave.start / step..end).contains(&first);
            let runs = !wave.failed && wave.points.len() < usize::from(wave.wanted);
            // One that failed is asked for again only by hand.
            let failed = wave.failed && wave.number > self.stale;
            if coming && (runs || failed) || runs && !ours {
                return;
            }
        }
        let wave = AudioRead::Wave { take, start: first * step, step: step as u16, points: count };
        if let Some((_, at)) = self.wanted.filter(|(wanted, at)| *wanted == wave && now - at < AGAIN) {
            return soon(AGAIN - (now - at));
        }
        self.wanted = Some((wave, now));
        commands.push(Command::Audio(wave));
    }

    fn tracks(&mut self, ui: &mut Ui, state: &State) {
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            let before = self.from;
            pick(ui, "From", &mut self.from, state);
            if self.from != before {
                // Until the recorder has told the new one's name.
                (self.name, self.named) = (String::new(), None);
                self.moved = ui.input(|i| i.time);
            }
            let known = state.audio.names.contains_key(&self.from);
            let field = TextEdit::singleline(&mut self.name).char_limit(NAME_LEN).desired_width(150.0);
            let response = ui.add_enabled(known, field);
            let name = self.name.clone();
            response.widget_info(|| {
                let mut info = WidgetInfo::labeled(Role::TextInput, known, "Name of the V-Track");
                info.current_text_value = Some(name.clone());
                info
            });
            let changed = self.named.as_ref().is_some_and(|(_, old)| *old != self.name.trim_end());
            let edit = Edit::Rename { take: self.from, name: self.name.trim_end().to_owned() };
            let open = state.audio.edit.as_ref().is_some_and(|edit| edit.is_open());
            let possible = known && changed && edit.message().is_some() && state.at_rest() && !open;
            let hint = "Up to 16 letters, digits and signs without accents. Needs a recorder that stands \
                        still and has answered the last edit.";
            if ui.add_enabled(possible, Button::new("Rename")).on_disabled_hover_text(hint).clicked() {
                self.asking = Some(edit);
            }
            ui.label(RichText::new(pieces(state, self.from)).color(theme::DIM));
            ui.add_space(16.0);
            pick(ui, "To", &mut self.to, state);
            let name = state.audio.names.get(&self.to).map_or("", |name| name);
            ui.add_space(4.0);
            ui.label(name);
            ui.add_space(4.0);
            ui.label(RichText::new(pieces(state, self.to)).color(theme::DIM));
        });
    }

    fn waveform(&mut self, ui: &mut Ui, state: &State, height: f32) {
        let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let ruler = Rect::from_min_size(all.min, vec2(all.width(), RULER));
        let lane = Rect::from_min_max(pos2(all.left(), all.bottom() - LANE), all.max);
        let wave = Rect::from_min_max(ruler.left_bottom(), lane.right_top());
        self.look_around(ui, all, ruler);
        self.mark(ui, wave);

        let view = self.view;
        let painter = ui.painter_at(all);
        painter.rect_filled(all, theme::ROUND, theme::GLASS);
        let rate = rate(state);
        for (block, text) in ticks(view, all.width(), rate) {
            let x = view.x(all, block);
            painter.vline(x, ruler.top() + 12.0..=wave.bottom(), Stroke::new(1.0, theme::WELL));
            painter.text(
                pos2(x + 3.0, ruler.top() + 2.0),
                Align2::LEFT_TOP,
                text,
                theme::digits(10.0),
                theme::LCD_DIM,
            );
        }
        let marked =
            Rect::from_x_y_ranges(view.x(all, self.span.start)..=view.x(all, self.span.end), wave.y_range());
        if self.span.blocks() > 0 {
            painter.rect_filled(marked, 0, theme::LCD_DIM.gamma_multiply(0.35));
        }
        let middle = wave.center().y;
        painter.hline(wave.x_range(), middle, Stroke::new(1.0, theme::LCD_DIM));
        for number in 0..(all.width() / POINT).ceil() as u32 {
            let at = view.start / view.step + number;
            let exact = self.peaks.exact(self.from, view.step, at);
            let Some(peak) = exact.or_else(|| self.peaks.rough(self.from, view.step, at)) else { continue };
            if peak == 0 {
                continue;
            }
            let below = f32::from(FULL_SCALE.saturating_sub(peak));
            let half = ((1.0 - below / FLOOR).max(0.0) * (wave.height() / 2.0 - 4.0)).max(1.5);
            let x = wave.left() + number as f32 * POINT;
            let bar = Rect::from_x_y_ranges(x..=x + POINT, middle - half..=middle + half);
            painter.rect_filled(bar, 0, if exact.is_some() { theme::LCD } else { theme::LCD_DIM });
        }
        if let Some(position) = state.position {
            painter.vline(view.x(all, position.blocks), wave.y_range(), Stroke::new(1.0, theme::PLAY));
        }
        let text = self.progress(state);
        painter.text(
            wave.left_top() + vec2(8.0, 6.0),
            Align2::LEFT_TOP,
            text,
            theme::text(12.0),
            theme::LCD_DIM,
        );

        // Where a copy would lie, on the same times.
        painter.hline(lane.x_range(), lane.top(), Stroke::new(1.0, theme::WELL));
        let length = self.span.blocks().max(1);
        let target = Rect::from_x_y_ranges(
            view.x(all, self.at)
                ..=view.x(all, self.at.saturating_add(length)).max(view.x(all, self.at) + 2.0),
            lane.top() + 5.0..=lane.bottom() - 4.0,
        );
        painter.rect_filled(target, theme::ROUND, theme::SOURCE.gamma_multiply(0.5));

        let Span { start, end } = self.span;
        if let Some(block) = handle(ui, all, ruler, view, "Start", start, theme::LCD) {
            self.span.start = block.min(end.saturating_sub(1));
        }
        if let Some(block) = handle(ui, all, ruler, view, "End", end, theme::LCD) {
            self.span.end = block.max(self.span.start + 1).min(MAX_BLOCK);
        }
        if let Some(block) = handle(ui, all, lane, view, "To", self.at, theme::SOURCE) {
            self.at = block;
        }
    }

    /// Zooms with the wheel, scrolls with Shift and the wheel or by the ruler.
    fn look_around(&mut self, ui: &Ui, all: Rect, ruler: Rect) {
        let id = ui.scope_id().with("ruler");
        let held = ui.interact(ruler, id, Sense::drag());
        let mut by = held.drag_delta().x;
        if let Some(pointer) =
            ui.ctx().pointer_hover_pos().filter(|p| ui.rect_contains_pointer(all) && all.contains(*p))
        {
            let steps = wheel(ui, id);
            if steps != 0.0 {
                self.view = self.view.zoomed(steps, pointer.x - all.left());
            }
            by += ui.input(|i| i.smooth_scroll_delta().x);
        }
        if by != 0.0 {
            // Whole points move at once, and the rest waits for the next ones.
            let total = by + ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
            let points = (total / POINT).trunc();
            ui.data_mut(|d| d.insert_temp(id, total - points * POINT));
            self.view =
                self.view.moved(f64::from(self.view.start) - f64::from(points) * f64::from(self.view.step));
        }
    }

    /// Dragging over the waveform marks a span.
    fn mark(&mut self, ui: &Ui, wave: Rect) {
        let response = ui.interact(wave, ui.scope_id().with("wave"), Sense::drag());
        response.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Waveform"));
        let block = |p: Pos2| self.view.block(wave, p.x.clamp(wave.left(), wave.right()));
        if response.drag_started() {
            self.anchor = ui.input(|i| i.pointer.press_origin()).map(block);
        }
        if let (true, Some(anchor), Some(pointer)) =
            (response.dragged(), self.anchor, response.interact_pointer_pos())
        {
            let other = block(pointer);
            self.span = Span { start: anchor.min(other), end: anchor.max(other) };
        }
    }

    fn progress(&self, state: &State) -> String {
        match &state.audio.wave {
            _ if !state.at_rest() => "The waveform is read while the recorder stands still.".into(),
            Some(wave) if wave.failed => "The recorder did not send this part.".into(),
            Some(wave) if wave.take == self.from && wave.points.len() < usize::from(wave.wanted) => {
                format!("Reading {} %", wave.points.len() * 100 / usize::from(wave.wanted))
            }
            _ => String::new(),
        }
    }

    fn times(&mut self, ui: &mut Ui, state: &State) {
        // A position that the computer counts is no place to cut at.
        let here = state.position.filter(|_| !state.position_counted).map(|p| p.blocks);
        let (rate, step) = (rate(state), self.view.step);
        ui.horizontal(|ui| {
            for (name, block) in
                [("Start", &mut self.span.start), ("End", &mut self.span.end), ("To", &mut self.at)]
            {
                let label = ui.label(RichText::new(name).color(theme::DIM));
                let shown = time_text(*block, rate);
                let now = *block;
                let drag = DragValue::new(block)
                    .range(0..=MAX_BLOCK)
                    .speed(step)
                    .update_while_editing(false)
                    .custom_formatter(|v, _| time_text(v as u32, rate))
                    // What was shown stands for the exact block.
                    .custom_parser(|text| {
                        if text.trim() == shown {
                            Some(now.into())
                        } else {
                            parse_time(text, rate).map(f64::from)
                        }
                    });
                ui.add(drag)
                    .labelled_by(label.id)
                    .on_hover_text("Seconds, 1:02.345, or blocks such as 2000b. Drag to change it.");
                let button = ui.add_enabled(here.is_some(), Button::new("Set").small());
                button.widget_info(|| {
                    WidgetInfo::labeled(
                        Role::Button,
                        here.is_some(),
                        format!("{name} at the recorder's position"),
                    )
                });
                if button.on_hover_text(format!("{name} at the recorder's position")).clicked() {
                    *block = here.unwrap_or(*block);
                }
                ui.add_space(8.0);
            }
            self.span.end = self.span.end.max(self.span.start);
            let length = format!("Length {}", time_text(self.span.blocks(), rate));
            ui.label(RichText::new(length).color(theme::DIM));
            ui.add_space(8.0);
            let middle = ui.max_rect().width() / 2.0;
            for (text, name, steps) in [("−", "Zoom out", -1.0), ("+", "Zoom in", 1.0)] {
                let button = ui.button(text);
                button.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
                if button.on_hover_text(name).clicked() {
                    self.view = self.view.zoomed(steps, middle);
                    self.moved = ui.input(|i| i.time);
                }
            }
            if ui.button("Read again").on_hover_text("After changes made on the recorder itself").clicked() {
                self.read_again(state);
                self.moved = 0.0;
                self.asked.clear();
                self.again = true;
            }
        });
    }

    fn tools(&mut self, ui: &mut Ui, state: &State) {
        let Self { from, to, span, at, .. } = *self;
        let open = state.audio.edit.as_ref().is_some_and(|edit| edit.is_open());
        ui.horizontal(|ui| {
            for (text, edit) in [
                ("COPY", Edit::Copy { from, span, to, at }),
                ("MOVE", Edit::Move { from, span, to, at }),
                ("INSERT", Edit::Insert { take: from, span }),
                ("CUT", Edit::Cut { take: from, span }),
                ("ERASE", Edit::Erase { take: from, span }),
                ("SWAP", Edit::Swap { a: from, b: to }),
                ("UNDO", Edit::Undo),
                ("REDO", Edit::Redo),
            ] {
                let possible = edit.message().is_some() && state.at_rest() && !open;
                let why = match edit {
                    _ if !state.at_rest() => "Stop the recorder first.",
                    _ if open => "The recorder has not answered the last edit yet.",
                    Edit::Swap { .. } => "Choose two different V-Tracks.",
                    _ => "Mark a span first: drag over the waveform.",
                };
                let button = ui.add_enabled(possible, Button::new(text).min_size(vec2(74.0, 26.0)));
                if button.on_disabled_hover_text(why).clicked() {
                    self.asking = Some(edit);
                }
            }
            ui.add_space(8.0);
            if let Some(edit) = &state.audio.edit {
                let colour = match edit.status {
                    EditStatus::Waiting | EditStatus::Sent => theme::LCD,
                    EditStatus::Confirmed => theme::PLAY,
                    _ => theme::RECORD,
                };
                ui.label(RichText::new(edit.to_string()).color(colour));
            }
        });
    }

    fn ask(&mut self, ui: &Ui, state: &State, commands: &mut Vec<Command>) {
        let Some(edit) = &self.asking else {
            return;
        };
        let (title, text) = edit.words(rate(state));
        let possible = state.at_rest();
        let text = if possible {
            text
        } else {
            "Stop the recorder first. Audio is edited only while it stands still.".into()
        };
        let Some(yes) = widgets::question(ui, "edit audio", &title, &text, "Go ahead", possible) else {
            return;
        };
        if let Some(edit) = self.asking.take().filter(|_| yes) {
            commands.push(Command::Edit { edit, confirmed: true });
        }
    }
}

/// The song's sample rate, or the most common one until the recorder tells it.
fn rate(state: &State) -> u32 {
    state.position.map_or(44_100, |position| position.sample_rate)
}

fn pieces(state: &State, take: VTrack) -> String {
    match state.audio.events.get(&take) {
        None => "...".into(),
        Some(0) => "empty".into(),
        Some(1) => "1 piece".into(),
        Some(count) => format!("{count} pieces"),
    }
}

/// Two menus, for the track and for its V-Track.
fn pick(ui: &mut Ui, name: &str, take: &mut VTrack, state: &State) {
    ui.label(RichText::new(name).color(theme::DIM));
    let track = title(Strip::Track(take.track()));
    if let Some(track) = menu(ui, &format!("{name} track"), &track, take.track(), |n| title(Strip::Track(n)))
    {
        // The one the track plays is the one people mean first.
        let plays = state.strip(Strip::Track(track))[Param::Take].get().unwrap_or(0);
        *take = VTrack::new(track, plays).unwrap_or_default();
    }
    let number = format!("V-Track {}", take.take() + 1);
    if let Some(chosen) =
        menu(ui, &format!("{name} V-Track"), &number, take.take(), |n| format!("V-Track {}", n + 1))
    {
        *take = VTrack::new(take.track(), chosen).unwrap_or_default();
    }
}

fn menu(ui: &mut Ui, name: &str, text: &str, now: u8, label: impl Fn(u8) -> String) -> Option<u8> {
    let button = ui.add(Button::new(text).min_size(vec2(84.0, 26.0)));
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}: {text}")));
    let mut chosen = None;
    Popup::menu(&button).show(|ui| {
        for number in 0..16 {
            if ui.selectable_label(number == now, label(number)).clicked() {
                chosen = Some(number);
                ui.close();
            }
        }
    });
    chosen
}

/// A flag in a row of its own. Returns the block it is dragged to.
fn handle(
    ui: &Ui,
    all: Rect,
    row: Rect,
    view: View,
    name: &str,
    block: u32,
    colour: egui::Color32,
) -> Option<u32> {
    let x = view.x(all, block);
    if !all.x_range().expand(1.0).contains(x) {
        return None;
    }
    // The end's flag hangs on the other side, so that both can be reached.
    let left = if name == "End" { x - 14.0 } else { x };
    let flag = Rect::from_x_y_ranges(left..=left + 14.0, row.y_range());
    let response: Response = ui.interact(flag, ui.scope_id().with(name), Sense::drag());
    response.widget_info(|| WidgetInfo::slider(true, block.into(), format!("{name} handle")));
    let lit = response.hovered() || response.dragged();
    let painter = ui.painter_at(all);
    painter.vline(x, all.y_range(), Stroke::new(if lit { 2.0 } else { 1.0 }, colour));
    painter.rect_filled(flag.shrink2(vec2(0.0, 3.0)), theme::ROUND, if lit { theme::TEXT } else { colour });
    let pointer = response.interact_pointer_pos().filter(|_| response.dragged());
    response.on_hover_text(name);
    pointer.map(|p| view.block(all, p.x.clamp(all.left(), all.right())))
}

/// Round times that leave enough room for their text.
fn ticks(view: View, width: f32, rate: u32) -> Vec<(u32, String)> {
    let second = f64::from(rate) / 16.0;
    let room = f64::from(90.0 / POINT) * f64::from(view.step) / second;
    let steps =
        [0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    let every = steps.into_iter().find(|s| *s >= room).unwrap_or(1200.0);
    let from = (f64::from(view.start) / second / every).ceil() as u64;
    let end = f64::from(view.start) + f64::from(width / POINT) * f64::from(view.step);
    (from..)
        .map(|n| n as f64 * every * second)
        .take_while(|block| *block < end)
        .map(|block| (block.round() as u32, time_text(block.round() as u32, rate)))
        .collect()
}
