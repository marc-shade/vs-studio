//! The notes of a channel, bar by bar, as a piano roll.

use crate::{
    adjust::{presses, wheel},
    theme,
};
use egui::{
    Align2, Button, CursorIcon, DragValue, Key, Modifiers, Popup, Pos2, Rect, RichText, Role, Sense, Stroke,
    StrokeKind, TextWrapMode, Ui, WidgetInfo, pos2, vec2,
};
use std::{collections::BTreeSet, mem, sync::Arc};
use vs_engine::{Note, Session, SongCommand, TICKS_PER_BAR, TICKS_PER_BEAT};

const KEYS: f32 = 40.0;
const RULER: f32 = 16.0;
const LANE: f32 = 44.0;
const ROW: f32 = 12.0;
/// A bar is at least this wide. Wider windows show up to four.
const BAR: f32 = 640.0;
/// The lowest height that is still of use.
pub const HEIGHT: f32 = 26.0 + RULER + LANE + 8.0 * ROW;
/// The end of a note this near to the pointer is dragged, not the note.
const END: f32 = 5.0;

/// Note values, in ticks. All of them divide a bar.
const VALUES: [(u32, &str); 8] = [
    (96, "1/1"),
    (48, "1/2"),
    (24, "1/4"),
    (12, "1/8"),
    (8, "1/8 triplet"),
    (6, "1/16"),
    (4, "1/16 triplet"),
    (3, "1/32"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    End,
    Velocity,
}

/// A note under the pointer's button.
#[derive(Clone, Copy)]
struct Held {
    note: Note,
    part: Part,
    from: Pos2,
    /// What it would be if the button went up now.
    now: Note,
}

/// Where ticks and keys are on the screen.
#[derive(Clone, Copy)]
struct Frame {
    roll: Rect,
    from: u32,
    to: u32,
    /// Width of a tick.
    tick: f32,
    /// The highest key in view, and how many there are.
    top: u8,
    rows: u8,
}

impl Frame {
    fn x(&self, tick: u32) -> f32 {
        self.roll.left() + (f64::from(tick) - f64::from(self.from)) as f32 * self.tick
    }

    fn y(&self, key: u8) -> f32 {
        self.roll.top() + (f32::from(self.top) - f32::from(key)) * ROW
    }

    fn shows(&self, key: u8) -> bool {
        key <= self.top && self.top - key < self.rows
    }

    /// The step of the grid and the key at a point.
    fn at(&self, point: Pos2, grid: u32) -> (u32, u8) {
        let ticks = ((point.x - self.roll.left()) / self.tick).max(0.0) as u32;
        let tick = (self.from + ticks - ticks % grid).min(self.to - 1);
        let row = ((point.y - self.roll.top()) / ROW).floor().clamp(0.0, f32::from(self.rows - 1)) as u8;
        (tick - (tick - self.from) % grid, self.top - row)
    }

    fn rect(&self, note: &Note) -> Rect {
        let left = self.x(note.start.clamp(self.from, self.to));
        let right = self.x(note.start.saturating_add(note.length.max(1)).clamp(self.from, self.to));
        let top = self.y(note.key);
        Rect::from_x_y_ranges(left..=right.max(left + 3.0) - 1.0, top + 1.0..=top + ROW - 1.0)
    }
}

pub struct Roll {
    /// Where the keyboard works: a tick on the grid and a key.
    cursor: (u32, u8),
    grid: u32,
    /// Length and velocity of new notes.
    length: u32,
    velocity: u8,
    /// The highest key in view.
    top: u8,
    selected: Option<Note>,
    /// The keyboard went to a place whose notes are read in the next frame.
    arriving: bool,
    held: Option<Held>,
    /// The notes in view, and what they were read from.
    notes: Vec<Note>,
    read: Option<(usize, u64, u8, u32, u32)>,
    /// The channel and bar the keys in view were chosen for.
    placed: Option<(u8, u16)>,
}

impl Default for Roll {
    fn default() -> Self {
        Self {
            cursor: (0, 60),
            grid: 6,
            length: 6,
            velocity: 100,
            top: 72,
            selected: None,
            arriving: false,
            held: None,
            notes: Vec::new(),
            read: None,
            placed: None,
        }
    }
}

pub use vs_engine::{key_name, place};

fn note_name(note: &Note) -> String {
    note.to_string()
}

fn replace(old: Note, new: Note) -> SongCommand {
    SongCommand::Notes { remove: vec![old], add: vec![new] }
}

fn remove(note: Note) -> SongCommand {
    SongCommand::Notes { remove: vec![note], add: Vec::new() }
}

impl Roll {
    /// `active` is whether the keyboard works here. `only` is whether the bars
    /// above are hidden for want of room.
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        channel: u8,
        bar: &mut u16,
        active: &mut bool,
        free: bool,
        only: bool,
    ) -> Vec<SongCommand> {
        let mut wishes = Vec::new();
        let song = &session.song;
        *bar = (*bar).min(song.bars() - 1);
        self.toolbar(ui, channel, *bar, active, only, &mut wishes);

        let size = vec2(ui.available_width(), ui.available_height().max(HEIGHT - 26.0));
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());
        let rows = ((all.height() - RULER - LANE) / ROW).floor().clamp(1.0, 128.0) as u8;
        let ruler = Rect::from_min_size(all.min + vec2(KEYS, 0.0), vec2(all.width() - KEYS, RULER));
        let roll = Rect::from_min_size(ruler.left_bottom(), vec2(ruler.width(), f32::from(rows) * ROW));
        let lane = Rect::from_min_max(roll.left_bottom() + vec2(0.0, 2.0), all.max);
        let shown = ((roll.width() / BAR) as u16).clamp(1, 4).min(song.bars() - *bar);
        let from = u32::from(*bar) * TICKS_PER_BAR;
        let to = from + u32::from(shown) * TICKS_PER_BAR;
        self.read(session, channel, from, to);
        self.place(channel, *bar, rows);
        if mem::take(&mut self.arriving) && self.selected.is_none() {
            self.selected = self.stands_on(from);
        }
        if *active && free {
            self.keys(ui, (from, to, song.end()), rows, channel, bar, active, &mut wishes);
        }
        let frame = Frame { roll, from, to, tick: roll.width() / (to - from) as f32, top: self.top, rows };
        let id = ui.scope_id().with("notes");
        if ui.rect_contains_pointer(all) {
            let steps = wheel(ui, id) as i32;
            self.top = (i32::from(self.top) + steps * 2).clamp(i32::from(rows) - 1, 127) as u8;
        }

        self.paper(ui, all, &frame);
        let rule = ui.interact(ruler, id.with("ruler"), Sense::click());
        rule.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Play from here"));
        if let Some(point) = rule.interact_pointer_pos().filter(|_| rule.clicked()) {
            wishes.push(SongCommand::Locate { tick: frame.at(point, self.grid).0 });
        }
        // Under the notes, so that a note takes the pointer first.
        let back = ui.interact(roll, id.with("roll"), Sense::click());
        back.widget_info(|| WidgetInfo::labeled(Role::Image, true, "Piano roll"));
        if back.clicked() {
            // A screen reader has no pointer: its note goes where the keyboard is.
            let at = back.interact_pointer_pos().map_or(self.cursor, |point| frame.at(point, self.grid));
            (self.cursor, *active) = (at, true);
            wishes.push(self.strike(channel));
        }
        self.notes_ui(ui, id, &frame, song.end(), active, &mut wishes);
        self.velocities(ui, id, &frame, lane, &mut wishes);

        let painter = ui.painter_at(all);
        if *active {
            let cell =
                Note { start: self.cursor.0, length: self.grid, channel, key: self.cursor.1, velocity: 1 };
            if frame.shows(cell.key) && (from..to).contains(&cell.start) {
                let stroke = Stroke::new(1.0, theme::TEXT);
                painter.rect_stroke(frame.rect(&cell).expand(1.0), 0, stroke, StrokeKind::Outside);
            }
            painter.rect_stroke(all, theme::ROUND, Stroke::new(1.0, theme::LCD_DIM), StrokeKind::Inside);
        }
        if (from..to).contains(&session.position) {
            painter.vline(
                frame.x(session.position),
                ruler.top()..=lane.bottom(),
                Stroke::new(1.0, theme::PLAY),
            );
        }
        wishes
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        channel: u8,
        bar: u16,
        active: &mut bool,
        only: bool,
        wishes: &mut Vec<SongCommand>,
    ) {
        ui.horizontal(|ui| {
            ui.set_min_height(26.0);
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            if only && ui.button("Back to the bars").on_hover_text("Esc").clicked() {
                *active = false;
            }
            let title = format!("Channel {}, from bar {}", channel + 1, bar + 1);
            ui.label(RichText::new(title).color(theme::LCD));
            ui.add_space(8.0);
            value(ui, "Grid", &mut self.grid);
            value(ui, "Length", &mut self.length);
            let label = ui.label(RichText::new("Velocity").color(theme::DIM));
            let drag = DragValue::new(&mut self.velocity).range(1..=127).update_while_editing(false);
            let field = ui.add(drag).labelled_by(label.id);
            // A drag is one change, when it ends.
            let done = field.drag_stopped() || field.changed() && !field.dragged();
            if let Some(note) = self.selected.filter(|note| done && note.velocity != self.velocity) {
                let new = Note { velocity: self.velocity, ..note };
                wishes.push(replace(note, new));
                self.selected = Some(new);
            }
            let delete = ui.add_enabled(self.selected.is_some(), Button::new("Delete note"));
            if let Some(note) = self.selected.filter(|_| delete.on_hover_text("Delete").clicked()) {
                wishes.push(remove(note));
                self.selected = None;
            }
            ui.add_space(8.0);
            let hint = "Click adds a note, a drag moves it, a drag at its end sets the length, \
                        a double click removes it.";
            ui.label(RichText::new(hint).color(theme::FAINT));
        });
    }

    /// The notes that sound in view, read again when the song changed.
    fn read(&mut self, session: &Session, channel: u8, from: u32, to: u32) {
        let of = (Arc::as_ptr(&session.song) as usize, session.revision, channel, from, to);
        if self.read != Some(of) {
            self.read = Some(of);
            self.notes = session.song.notes(channel, from, to);
            self.selected = self.selected.filter(|note| self.notes.contains(note));
            // What was held may be gone.
            self.held = self.held.filter(|held| self.notes.contains(&held.note));
        }
    }

    /// Brings the notes of another bar or channel into view, and keeps the
    /// keys in range.
    fn place(&mut self, channel: u8, bar: u16, rows: u8) {
        if self.placed != Some((channel, bar)) {
            let first = u32::from(bar) * TICKS_PER_BAR;
            if !(first..first + TICKS_PER_BAR).contains(&self.cursor.0) {
                self.cursor.0 = first;
            }
            let keys = || self.notes.iter().map(|note| note.key);
            let seen = |key: u8| key <= self.top && self.top - key < rows;
            if self.placed.is_none_or(|(c, _)| c != channel) || !keys().any(seen) {
                let middle = match (keys().min(), keys().max()) {
                    (Some(low), Some(high)) => low.midpoint(high),
                    _ => self.cursor.1,
                };
                self.top = middle.saturating_add(rows / 2);
            }
            self.placed = Some((channel, bar));
        }
        self.top = self.top.clamp(rows - 1, 127);
    }

    fn select(&mut self, note: Note) {
        self.selected = Some(note);
        self.velocity = note.velocity;
    }

    /// The note the keyboard is on that can be changed in this view: one
    /// that begins in it.
    fn stands_on(&self, from: u32) -> Option<Note> {
        self.under().filter(|note| note.start >= from)
    }

    /// The note that sounds where the keyboard is.
    fn under(&self) -> Option<Note> {
        let (tick, key) = self.cursor;
        let covers = |n: &&Note| n.key == key && (n.start..n.start + n.length.max(1)).contains(&tick);
        self.notes.iter().find(covers).copied()
    }

    /// A new note where the keyboard is.
    fn strike(&mut self, channel: u8) -> SongCommand {
        let (start, key) = self.cursor;
        let note = Note { start, length: self.length, channel, key, velocity: self.velocity };
        self.selected = Some(note);
        SongCommand::Notes { remove: Vec::new(), add: vec![note] }
    }

    #[allow(clippy::too_many_arguments)]
    fn keys(
        &mut self,
        ui: &Ui,
        (from, to, end): (u32, u32, u32),
        rows: u8,
        channel: u8,
        bar: &mut u16,
        active: &mut bool,
        wishes: &mut Vec<SongCommand>,
    ) {
        let plain = |key| presses(ui, key, Modifiers::NONE);
        let shifted = |key| presses(ui, key, Modifiers::SHIFT);
        let mut tick = i64::from(self.cursor.0)
            + i64::from(plain(Key::ArrowRight) - plain(Key::ArrowLeft)) * i64::from(self.grid)
            + i64::from(plain(Key::PageDown) - plain(Key::PageUp)) * i64::from(TICKS_PER_BAR);
        tick = tick.clamp(0, i64::from(end) - 1);
        let within = tick % i64::from(TICKS_PER_BAR);
        let tick = (tick - within % i64::from(self.grid)) as u32;
        let key = i32::from(self.cursor.1) + plain(Key::ArrowUp) - plain(Key::ArrowDown)
            + 12 * (shifted(Key::ArrowUp) - shifted(Key::ArrowDown));
        let cursor = (tick, key.clamp(0, 127) as u8);
        if cursor != self.cursor {
            // The keyboard changes the note it stands on.
            self.cursor = cursor;
            self.selected = None;
            if let Some(note) = self.stands_on(from) {
                self.select(note);
            }
        }
        if !(from..to).contains(&tick) {
            // What is there is known when it is in view.
            *bar = (tick / TICKS_PER_BAR) as u16;
            self.arriving = true;
        }
        // The keyboard's place stays in view.
        self.top = self.top.max(self.cursor.1).min(self.cursor.1.saturating_add(rows - 1));

        let near = self.selected;
        if plain(Key::Enter) > 0 {
            match self.under() {
                // A note from an earlier bar is changed there, and no other
                // one of its key begins while it sounds.
                Some(note) if note.start < from => {}
                Some(note) => wishes.push(remove(note)),
                None => wishes.push(self.strike(channel)),
            }
        } else if plain(Key::Delete) + plain(Key::Backspace) > 0 {
            wishes.extend(near.map(remove));
            self.selected = None;
        } else if let Some(note) = near {
            let louder = plain(Key::Plus) + plain(Key::Equals) + shifted(Key::Plus) - plain(Key::Minus);
            let longer = plain(Key::CloseBracket) - plain(Key::OpenBracket);
            let velocity = (i32::from(note.velocity) + 8 * louder).clamp(1, 127) as u8;
            let room = i64::from(end - note.start);
            let length = i64::from(note.length) + i64::from(longer) * i64::from(self.grid);
            // A note without a length keeps none until it is made longer.
            let least = i64::from(note.length.min(1));
            let new = Note { velocity, length: length.clamp(least, room.max(least)) as u32, ..note };
            if new != note {
                wishes.push(replace(note, new));
                self.select(new);
            }
        }
        if plain(Key::Escape) > 0 {
            *active = false;
        }
    }

    /// Keys, bars and the grid, under everything else.
    fn paper(&self, ui: &Ui, all: Rect, frame: &Frame) {
        let Frame { roll, from, to, .. } = *frame;
        let painter = ui.painter_at(all);
        painter.rect_filled(all, theme::ROUND, theme::GLASS);
        for key in (0..frame.rows).map(|row| frame.top - row) {
            let y = frame.y(key);
            if matches!(key % 12, 1 | 3 | 6 | 8 | 10) {
                let row = Rect::from_min_size(pos2(all.left(), y), vec2(all.width(), ROW));
                painter.rect_filled(row, 0, theme::WELL);
            }
            if key % 12 == 0 {
                painter.hline(all.x_range(), y + ROW, Stroke::new(1.0, theme::LINE));
                let at = pos2(all.left() + 4.0, y + ROW / 2.0);
                painter.text(at, Align2::LEFT_CENTER, key_name(key), theme::digits(10.0), theme::LCD_DIM);
            }
        }
        painter.vline(roll.left(), all.y_range(), Stroke::new(1.0, theme::LINE));
        let step = self.grid.min(TICKS_PER_BEAT);
        for tick in (from..to).step_by(step as usize) {
            let within = tick % TICKS_PER_BAR;
            let (x, top) = (frame.x(tick), all.top());
            let text = |text: String, ink| {
                painter.text(pos2(x + 3.0, top + 2.0), Align2::LEFT_TOP, text, theme::digits(10.0), ink);
            };
            let ink = if within == 0 {
                text((tick / TICKS_PER_BAR + 1).to_string(), theme::LCD);
                theme::LCD_DIM
            } else if within.is_multiple_of(TICKS_PER_BEAT) {
                if frame.tick * TICKS_PER_BEAT as f32 >= 40.0 {
                    text(format!(".{}", within / TICKS_PER_BEAT + 1), theme::LCD_DIM);
                }
                theme::LINE
            } else if frame.tick * step as f32 >= 8.0 {
                theme::LINE.gamma_multiply(0.45)
            } else {
                continue;
            };
            painter.vline(x, top + RULER..=roll.bottom(), Stroke::new(1.0, ink));
        }
    }

    /// One note after a drag of the pointer from where it was pressed to `to`.
    fn dragged(&self, held: &Held, to: Pos2, frame: &Frame, end: u32) -> Note {
        let grid = i64::from(self.grid);
        let ticks = (f64::from((to.x - held.from.x) / frame.tick) / grid as f64).round() as i64 * grid;
        let keys = (f64::from(held.from.y - to.y) / f64::from(ROW)).round() as i64;
        let mut note = held.note;
        match held.part {
            Part::Body => {
                note.start = (i64::from(note.start) + ticks).clamp(0, i64::from(end) - 1) as u32;
                note.key = (i64::from(note.key) + keys).clamp(0, 127) as u8;
            }
            Part::End => {
                let room = i64::from(end - note.start);
                note.length = (i64::from(note.length) + ticks).clamp(1, room) as u32;
            }
            Part::Velocity => {}
        }
        note
    }

    fn notes_ui(
        &mut self,
        ui: &Ui,
        id: egui::Id,
        frame: &Frame,
        end: u32,
        active: &mut bool,
        wishes: &mut Vec<SongCommand>,
    ) {
        let painter = ui.painter_at(frame.roll);
        let mut seen = BTreeSet::new();
        for note in self.notes.clone() {
            // A note from an earlier bar is shown and changed there.
            if note.start < frame.from {
                if frame.shows(note.key) {
                    painter.rect_filled(frame.rect(&note), 2, theme::LCD_DIM.gamma_multiply(0.5));
                }
                continue;
            }
            if !seen.insert((note.start, note.key)) {
                continue;
            }
            let rect = frame.rect(&note);
            let mut shown = note;
            if frame.shows(note.key) {
                let response = ui.interact(rect, id.with((note.start, note.key)), Sense::click_and_drag());
                let selected = self.selected == Some(note);
                response.widget_info(|| WidgetInfo::selected(Role::Button, true, selected, note_name(&note)));
                let at_end = |point: Pos2| rect.width() > 2.0 * END && point.x > rect.right() - END;
                if response.hover_pos().is_some_and(at_end) {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                if response.drag_started() {
                    let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(rect.center());
                    let part = if at_end(from) { Part::End } else { Part::Body };
                    self.held = Some(Held { note, part, from, now: note });
                    self.select(note);
                    *active = true;
                }
                let ours = |held: &Held| held.note == note && held.part != Part::Velocity;
                if let Some(held) = self.held.filter(ours) {
                    if let Some(to) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                        let now = self.dragged(&held, to, frame, end);
                        self.held = Some(Held { now, ..held });
                    }
                    shown = self.held.map_or(note, |held| held.now);
                    if response.drag_stopped() {
                        self.held = None;
                        if shown != note {
                            wishes.push(replace(note, shown));
                            self.select(shown);
                            self.cursor =
                                (shown.start - (shown.start % TICKS_PER_BAR) % self.grid, shown.key);
                        }
                    }
                }
                if response.double_clicked() {
                    wishes.push(remove(note));
                    self.selected = None;
                } else if response.clicked() {
                    self.select(note);
                    self.cursor = (note.start - (note.start % TICKS_PER_BAR) % self.grid, note.key);
                    *active = true;
                }
                response.on_hover_text(note_name(&shown));
            }
            if frame.shows(shown.key) {
                let lit = self.selected == Some(note) || shown != note;
                let strength = 0.45 + 0.55 * f32::from(shown.velocity) / 127.0;
                let fill = if lit { theme::TEXT } else { theme::LCD.gamma_multiply(strength) };
                painter.rect_filled(frame.rect(&shown), 2, fill);
            }
        }
    }

    /// One stem for each note that starts in view. Dragging it sets how hard
    /// the key is struck.
    fn velocities(
        &mut self,
        ui: &Ui,
        id: egui::Id,
        frame: &Frame,
        lane: Rect,
        wishes: &mut Vec<SongCommand>,
    ) {
        let painter = ui.painter_at(lane.expand2(vec2(KEYS, 0.0)));
        painter.hline(lane.x_range(), lane.top() - 1.0, Stroke::new(1.0, theme::LINE));
        let at = pos2(lane.left() - KEYS + 4.0, lane.center().y);
        painter.text(at, Align2::LEFT_CENTER, "VEL", theme::digits(10.0), theme::LCD_DIM);
        let mut seen = BTreeSet::new();
        for note in self.notes.clone() {
            if note.start < frame.from || !seen.insert((note.start, note.key)) {
                continue;
            }
            let x = frame.x(note.start);
            let stem = Rect::from_x_y_ranges(x..=x + 5.0, lane.y_range());
            let response = ui.interact(stem, id.with(("velocity", note.start, note.key)), Sense::drag());
            let name = format!("Velocity of {}", note_name(&note));
            response.widget_info(|| WidgetInfo::slider(true, note.velocity.into(), &name));
            if response.drag_started() {
                let from = ui.input(|i| i.pointer.press_origin()).unwrap_or(stem.center());
                self.held = Some(Held { note, part: Part::Velocity, from, now: note });
                self.select(note);
            }
            let mut shown = note;
            let ours = |held: &Held| held.note == note && held.part == Part::Velocity;
            if let Some(held) = self.held.filter(ours) {
                if let Some(to) = response.interact_pointer_pos().filter(|_| response.dragged()) {
                    let part = (lane.bottom() - to.y) / lane.height();
                    let velocity = (part * 127.0).round().clamp(1.0, 127.0) as u8;
                    self.held = Some(Held { now: Note { velocity, ..note }, ..held });
                }
                shown = self.held.map_or(note, |held| held.now);
                if response.drag_stopped() {
                    self.held = None;
                    if shown != note {
                        wishes.push(replace(note, shown));
                        self.select(shown);
                    }
                }
            }
            let height = (lane.height() - 4.0) * f32::from(shown.velocity) / 127.0;
            let lit = self.selected == Some(note) || response.hovered() || shown != note;
            let bar = Rect::from_x_y_ranges(x..=x + 4.0, lane.bottom() - height..=lane.bottom());
            painter.rect_filled(bar, 1, if lit { theme::TEXT } else { theme::LCD });
            response.on_hover_text(format!("Velocity {}", shown.velocity));
        }
    }
}

/// A menu of note values.
fn value(ui: &mut Ui, name: &str, ticks: &mut u32) {
    let text = VALUES.iter().find(|(value, _)| value == ticks).map_or("?", |(_, text)| text);
    let button = ui.button(format!("{name} {text}"));
    button.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("{name}: {text}")));
    Popup::menu(&button).show(|ui| {
        for (value, text) in VALUES {
            if ui.selectable_label(*ticks == value, text).clicked() {
                *ticks = value;
                ui.close();
            }
        }
    });
}
