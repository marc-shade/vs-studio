//! The song: 16 channels by bars, its file and settings, and under them the
//! notes of the selected bar.

use crate::{
    adjust::presses,
    notes::{self, Roll},
    theme,
    widgets::{self, Lit},
};
use egui::{
    Align2, Button, DragValue, Id, Key, Modifiers, Popup, Rect, RichText, Role, ScrollArea, Sense, Stroke,
    StrokeKind, TextEdit, TextWrapMode, Ui, WidgetInfo, pos2, vec2,
};
use std::{mem, sync::Arc};
use vs_engine::{
    Clip, Clock, Command, Link, MAX_BARS, Opened, Playback, Session, SongCommand, State, TEMPI,
    TICKS_PER_BAR, TICKS_PER_BEAT,
};
use vs_link::SongFiles;

const LABEL: f32 = 150.0;
const HEAD: f32 = 18.0;
const CELL: f32 = 30.0;
/// Room for the bar that scrolls the bars.
const SCROLL: f32 = 10.0;
/// Without a port of its own, what plays or is played is on this one.
const RECORDER: &str = "Recorder's port";
/// Rows of the channels are between these heights.
const LINES: std::ops::RangeInclusive<f32> = 13.0..=20.0;

/// A song that waits for a yes, because the one from now has unsaved changes.
enum Pending {
    New,
    /// `moves` says whether its controllers may move the recorder's mixer.
    Open {
        name: String,
        opened: Opened,
        moves: bool,
    },
}

/// A question that is open.
enum Asking {
    /// With the song's revision when it was asked: what would be lost is
    /// what was there to see.
    Discard(u64, Pending),
    /// The name of a file that holds another song.
    Replace(String),
}

/// What a bar holds on one channel.
#[derive(Clone, Copy, Default)]
struct Cell {
    notes: u16,
    others: bool,
    /// A note from an earlier bar sounds at the start of this one.
    sounding: bool,
}

/// The cells of the whole song, counted again when it changed.
#[derive(Default)]
struct Counts {
    of: Option<(usize, u64)>,
    bars: Vec<[Cell; 16]>,
}

impl Counts {
    fn follow(&mut self, session: &Session) {
        let of = (Arc::as_ptr(&session.song) as usize, session.revision);
        if self.of == Some(of) {
            return;
        }
        self.of = Some(of);
        self.bars = vec![[Cell::default(); 16]; usize::from(session.song.bars())];
        let mut held = [[false; 128]; 16];
        let mut events = session.song.events().iter().peekable();
        for (bar, begin) in self.bars.iter_mut().zip((0..).step_by(TICKS_PER_BAR as usize)) {
            for (cell, keys) in bar.iter_mut().zip(&held) {
                cell.sounding = keys.contains(&true);
            }
            while let Some(event) = events.next_if(|event| event.tick < begin + TICKS_PER_BAR) {
                let cell = &mut bar[usize::from(event.channel())];
                match event.key() {
                    Some((key, velocity)) => {
                        held[usize::from(event.channel())][usize::from(key)] = velocity > 0;
                        cell.notes = cell.notes.saturating_add(u16::from(velocity > 0));
                    }
                    None => cell.others = true,
                }
            }
        }
    }
}

/// How something of this page ended, shown beside the engine's own notice.
struct Told {
    good: bool,
    text: String,
    /// The engine's notices it stays with: the one from before and the next.
    with: Vec<String>,
}

pub struct Arrange {
    files: Result<SongFiles, String>,
    /// The name as typed, and the song's name it was made from.
    name: String,
    named: Option<String>,
    asking: Option<Asking>,
    told: Option<Told>,
    channel: u8,
    bar: u16,
    /// The selected bar is to be scrolled into view.
    reveal: bool,
    /// The keyboard works in the notes, not in the bars.
    in_notes: bool,
    /// Ctrl+S was pressed.
    saving: bool,
    clip: Option<(u16, Clip)>,
    counts: Counts,
    roll: Roll,
    /// The bar the playing song was last shown in.
    followed: u16,
}

impl Default for Arrange {
    fn default() -> Self {
        Self::new(SongFiles::open())
    }
}

/// Writes the song and says so. What comes back is for the page to tell.
fn write(
    files: &SongFiles,
    name: String,
    session: &Session,
    wishes: &mut Vec<SongCommand>,
) -> (bool, String) {
    match files.save(&name, &session.song, session.moves) {
        Ok(_) => {
            wishes.push(SongCommand::Saved { name, revision: session.revision });
            (true, session.song.too_big_for_atari().unwrap_or_default())
        }
        Err(why) => (false, why),
    }
}

fn cell_name(channel: u8, bar: u16, cell: Cell) -> String {
    let holds = match cell {
        Cell { notes: 0, sounding: true, .. } => "a note from before sounds on".to_owned(),
        Cell { notes: 0, others: false, .. } => "empty".to_owned(),
        Cell { notes: 0, others: true, .. } => "no notes, other events".to_owned(),
        Cell { notes: 1, .. } => "1 note".to_owned(),
        Cell { notes, .. } => format!("{notes} notes"),
    };
    format!("Channel {}, bar {}: {holds}", channel + 1, bar + 1)
}

impl Arrange {
    pub fn new(files: Result<SongFiles, String>) -> Self {
        Self {
            files,
            name: String::new(),
            named: None,
            asking: None,
            told: None,
            channel: 0,
            bar: 0,
            reveal: false,
            in_notes: false,
            saving: false,
            clip: None,
            counts: Counts::default(),
            roll: Roll::default(),
            followed: 0,
        }
    }

    /// `free` is whether the keyboard belongs to the page.
    pub fn ui(&mut self, ui: &mut Ui, state: &State, free: bool) -> Vec<Command> {
        let session = &state.session;
        let (mut wishes, mut commands) = (Vec::new(), Vec::new());
        self.follow(session);
        let was_in_notes = self.in_notes;
        if free {
            self.keys(ui, state, &mut wishes);
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            self.files_ui(ui, session, &mut wishes);
            ui.add_space(10.0);
            self.settings(ui, session, &mut wishes);
            ui.add_space(10.0);
            ui.label(RichText::new("Keyboard").color(theme::DIM));
            let (rect, _) = ui.allocate_exact_size(vec2(170.0, 26.0), Sense::hover());
            let id = ui.scope_id().with("keyboard");
            let ports = &state.ports;
            if let Some(port) = port(ui, id, rect, "Keyboard", RECORDER, &ports.keyboard, &ports.inputs) {
                commands.push(Command::Keyboard { port });
            }
        });
        self.status(ui, state);

        // Low windows show the bars or the notes, not both.
        let room = ui.available_height();
        let low = room < HEAD + LINES.start() * 16.0 + SCROLL + 4.0 + notes::HEIGHT;
        if !(low && self.in_notes) {
            let line = ((room * 0.4 - HEAD) / 16.0).floor().clamp(*LINES.start(), *LINES.end());
            self.grid(ui, state, line, &mut wishes, &mut commands);
            ui.add_space(4.0);
        }
        if !low || self.in_notes {
            let bar = self.bar;
            // The key that led into the notes is not one for them.
            let free = free && was_in_notes;
            let (channel, in_notes) = (self.channel, &mut self.in_notes);
            wishes.extend(self.roll.ui(ui, session, channel, &mut self.bar, in_notes, free, low));
            self.reveal |= self.bar != bar;
        }
        self.ask(ui, session, &mut wishes);
        commands.extend(wishes.into_iter().map(Command::Song));
        commands
    }

    fn follow(&mut self, session: &Session) {
        self.counts.follow(session);
        self.bar = self.bar.min(session.song.bars() - 1);
        if self.named != session.name {
            self.named.clone_from(&session.name);
            self.name = session.name.clone().unwrap_or_default();
        }
        if let Some(told) = &mut self.told
            && !told.with.contains(&session.notice)
        {
            if told.with.len() < 2 {
                told.with.push(session.notice.clone());
            } else {
                self.told = None;
            }
        }
    }

    fn tell(&mut self, good: bool, text: String, session: &Session) {
        self.told = Some(Told { good, text, with: vec![session.notice.clone()] });
    }

    fn keys(&mut self, ui: &Ui, state: &State, wishes: &mut Vec<SongCommand>) {
        let session = &state.session;
        let command = |key| ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key));
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) || command(Key::Y) {
            wishes.push(SongCommand::Redo);
        } else if command(Key::Z) {
            wishes.push(SongCommand::Undo);
        }
        self.saving = command(Key::S);
        let plain = |key| presses(ui, key, Modifiers::NONE);
        // Space is the recorder's while there is one.
        let alone = presses(ui, Key::Space, Modifiers::SHIFT)
            + if state.link == Link::Online { 0 } else { plain(Key::Space) };
        if alone > 0 {
            wishes.push(play_or_stop(session));
        }
        if plain(Key::C) > 0 {
            self.copy(session);
        }
        if plain(Key::V) > 0 {
            wishes.extend(self.paste());
        }
        if self.in_notes {
            return;
        }
        let bar = i32::from(self.bar) + plain(Key::ArrowRight) - plain(Key::ArrowLeft);
        let last = session.song.bars() - 1;
        let bar = if plain(Key::Home) > 0 { 0 } else { bar.clamp(0, i32::from(last)) as u16 };
        let bar = if plain(Key::End) > 0 { last } else { bar };
        self.reveal |= bar != self.bar;
        self.bar = bar;
        let channel = i32::from(self.channel) + plain(Key::ArrowDown) - plain(Key::ArrowUp);
        self.channel = channel.clamp(0, 15) as u8;
        if plain(Key::Enter) > 0 {
            self.in_notes = true;
        }
        if plain(Key::Delete) + plain(Key::Backspace) > 0 {
            wishes.push(SongCommand::ClearBar { bar: self.bar });
        }
        if plain(Key::L) > 0 {
            wishes.push(SongCommand::Locate { tick: u32::from(self.bar) * TICKS_PER_BAR });
        }
    }

    fn copy(&mut self, session: &Session) {
        self.clip = Some((self.bar, session.song.copy_bar(self.bar, session.moves)));
        self.tell(true, format!("Bar {} is copied.", self.bar + 1), session);
    }

    fn paste(&self) -> Option<SongCommand> {
        let (_, clip) = self.clip.as_ref()?;
        Some(SongCommand::Paste { bar: self.bar, clip: clip.clone() })
    }

    fn files_ui(&mut self, ui: &mut Ui, session: &Session, wishes: &mut Vec<SongCommand>) {
        let files = match &self.files {
            Ok(files) => files,
            Err(why) => {
                ui.label(RichText::new(why).color(theme::RECORD));
                return;
            }
        };
        let stopped = session.playback == Playback::Stopped;
        let label = ui.label(RichText::new("Song").color(theme::DIM));
        ui.add(TextEdit::singleline(&mut self.name).desired_width(170.0)).labelled_by(label.id);
        let name = self.name.trim().to_owned();
        let save = ui.add_enabled(!name.is_empty(), Button::new("Save"));
        let folder = files.folder().display();
        let save = save.on_hover_text(format!("Ctrl+S. Songs are MIDI files in {folder}."));
        let (mut told, mut replaces) = (None, None);
        if save.clicked() || mem::take(&mut self.saving) {
            if name.is_empty() {
                told = Some((false, "Give the song a name first.".to_owned()));
            } else if session.name.as_ref() != Some(&name) && files.holds(&name) {
                // The file is another song's.
                replaces = Some(name);
            } else {
                told = Some(write(files, name, session, wishes));
            }
        }
        let open =
            ui.add_enabled(stopped, Button::new("Open...")).on_disabled_hover_text("Stop the song first.");
        let mut chosen = None;
        Popup::menu(&open).show(|ui| match files.names() {
            Ok(names) if names.is_empty() => {
                ui.label(RichText::new("No song is saved yet.").color(theme::DIM));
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
        let mut wanted = None;
        if let Some(name) = chosen {
            match files.load(&name) {
                Ok((opened, moves)) => wanted = Some(Pending::Open { name, opened, moves }),
                Err(why) => told = Some((false, why)),
            }
        }
        let new = ui.add_enabled(stopped, Button::new("New")).on_disabled_hover_text("Stop the song first.");
        if new.clicked() {
            wanted = Some(Pending::New);
        }
        if let Some((good, text)) = told {
            self.tell(good, text, session);
        }
        match wanted {
            Some(pending) if session.unsaved => {
                self.asking = Some(Asking::Discard(session.revision, pending));
            }
            Some(pending) => self.replace(pending, false, session, wishes),
            None => self.asking = replaces.map(Asking::Replace).or(self.asking.take()),
        }
    }

    fn replace(
        &mut self,
        pending: Pending,
        confirmed: bool,
        session: &Session,
        wishes: &mut Vec<SongCommand>,
    ) {
        self.told = None;
        match pending {
            Pending::New => {
                // A name that was typed was for the song that goes.
                self.name.clear();
                wishes.push(SongCommand::New { confirmed });
            }
            Pending::Open { name, opened, moves } => {
                // What the song has differently from its file.
                if !opened.changes.is_empty() {
                    self.tell(true, opened.changes.join(" "), session);
                }
                wishes.push(SongCommand::Open { name: Some(name), song: opened.song, moves, confirmed });
            }
        }
        (self.bar, self.in_notes, self.reveal) = (0, false, true);
    }

    /// The question before a song with unsaved changes is replaced, or the
    /// file of another song.
    fn ask(&mut self, ui: &Ui, session: &Session, wishes: &mut Vec<SongCommand>) {
        let stopped = session.playback == Playback::Stopped;
        let lost = if stopped {
            "The song has changes that are not saved. They would be lost."
        } else {
            "Stop the song first."
        };
        let (title, text, yes, possible) = match &self.asking {
            None => return,
            Some(Asking::Discard(revision, _)) if *revision != session.revision => {
                // What would be lost now is not what the question was about.
                self.asking = None;
                self.tell(false, "The song changed meanwhile. Nothing was discarded.".into(), session);
                // The line that says so is drawn before this.
                ui.ctx().request_repaint();
                return;
            }
            Some(Asking::Discard(_, Pending::New)) => {
                ("Start a new song?".to_owned(), lost, "Discard the changes", stopped)
            }
            Some(Asking::Discard(_, Pending::Open { name, .. })) => {
                (format!("Open \"{name}\"?"), lost, "Discard the changes", stopped)
            }
            Some(Asking::Replace(name)) => (
                format!("Replace \"{name}\"?"),
                "Another song is saved under this name. It would be replaced.",
                "Replace",
                true,
            ),
        };
        let Some(agreed) = widgets::question(ui, "replace song", &title, text, yes, possible) else {
            return;
        };
        match self.asking.take().filter(|_| agreed) {
            Some(Asking::Discard(_, pending)) => self.replace(pending, true, session, wishes),
            Some(Asking::Replace(name)) => {
                if let Ok(files) = &self.files {
                    let (good, text) = write(files, name, session, wishes);
                    self.tell(good, text, session);
                }
            }
            None => {}
        }
    }

    fn settings(&mut self, ui: &mut Ui, session: &Session, wishes: &mut Vec<SongCommand>) {
        let stopped = session.playback == Playback::Stopped;
        let song = &session.song;
        let label = ui.label(RichText::new("Tempo").color(theme::DIM));
        let mut bpm = song.bpm();
        let drag = DragValue::new(&mut bpm).range(TEMPI).speed(0.25).update_while_editing(false);
        if ui.add(drag.suffix(" BPM")).labelled_by(label.id).changed() {
            wishes.push(SongCommand::Tempo { bpm });
        }
        let label = ui.label(RichText::new("Bars").color(theme::DIM));
        let mut bars = song.bars();
        let drag = DragValue::new(&mut bars).range(1..=MAX_BARS).speed(0.1).update_while_editing(false);
        let field = ui.add_enabled(stopped, drag).labelled_by(label.id);
        if field.on_disabled_hover_text("Stop the song first.").changed() {
            wishes.push(SongCommand::Bars { bars });
        }
        let lamps = [
            (
                "LOOP",
                56.0,
                "Loop: at its end the song starts again",
                session.looping,
                theme::LCD,
                SongCommand::Loop { on: !session.looping },
            ),
            (
                "CAPTURE",
                74.0,
                "Capture: what is played on the keyboard or moved on the mixer goes into the playing song",
                session.capture,
                theme::RECORD,
                SongCommand::Capture { on: !session.capture },
            ),
            (
                "MIXER MOVES",
                98.0,
                "Mixer moves: controllers in the song move the recorder's mixer",
                session.moves,
                theme::LCD,
                SongCommand::Moves { on: !session.moves },
            ),
        ];
        for (text, width, name, on, colour, wish) in lamps {
            if widgets::lamp(ui, vec2(width, 26.0), text, name, Lit::Shown(on), colour).clicked() {
                wishes.push(wish);
            }
        }
        let clocks = [
            (
                Clock::Internal,
                "Clock: computer",
                "The computer keeps the time, started by the recorder's transport.",
            ),
            (Clock::Recorder, "Clock: recorder", "The song follows the MIDI clock the recorder sends."),
        ];
        let now = clocks.iter().find(|(clock, ..)| *clock == session.clock).map_or("Clock", |c| c.1);
        let clock = ui.add_enabled(stopped, Button::new(now)).on_disabled_hover_text("Stop the song first.");
        Popup::menu(&clock).show(|ui| {
            for (source, text, hint) in clocks {
                if ui.selectable_label(session.clock == source, text).on_hover_text(hint).clicked() {
                    wishes.push(SongCommand::Clock { source });
                    ui.close();
                }
            }
        });
        let text = if stopped { "PLAY SONG" } else { "STOP SONG" };
        let name = "Play the song without the recorder (Shift+Space). With the recorder's own transport, \
                    the song follows it.";
        if widgets::lamp(ui, vec2(92.0, 26.0), text, name, Lit::Shown(!stopped), theme::PLAY).clicked() {
            wishes.push(play_or_stop(session));
        }
        for (text, possible, hint, wish) in [
            ("Undo", session.can_undo, "Ctrl+Z", SongCommand::Undo),
            ("Redo", session.can_redo, "Ctrl+Shift+Z", SongCommand::Redo),
        ] {
            if ui.add_enabled(possible, Button::new(text)).on_hover_text(hint).clicked() {
                wishes.push(wish);
            }
        }
        ui.add_space(10.0);
        let bar = self.bar + 1;
        if ui.button("Copy bar").on_hover_text(format!("Bar {bar}, all channels (C)")).clicked() {
            self.copy(session);
        }
        let from = self.clip.as_ref().map(|(from, _)| from + 1);
        let hint = from.map_or("Copy a bar first.".into(), |from| format!("Bar {from} into bar {bar} (V)"));
        let paste = ui.add_enabled(from.is_some(), Button::new("Paste bar"));
        if paste.on_hover_text(&hint).on_disabled_hover_text(&hint).clicked() {
            wishes.extend(self.paste());
        }
        if ui.button("Clear bar").on_hover_text(format!("Bar {bar}, all channels (Delete)")).clicked() {
            wishes.push(SongCommand::ClearBar { bar: self.bar });
        }
        ui.add_space(10.0);
        let at = session.position;
        let text = format!("{:>3}.{}", at / TICKS_PER_BAR + 1, at % TICKS_PER_BAR / TICKS_PER_BEAT + 1);
        ui.label(RichText::new(text).font(theme::digits(18.0)).color(theme::LCD))
            .on_hover_text("Bar and beat of the song");
    }

    fn status(&self, ui: &mut Ui, state: &State) {
        let session = &state.session;
        ui.horizontal(|ui| {
            ui.set_min_height(18.0);
            ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
            if session.unsaved {
                ui.label(RichText::new("Not saved.").color(theme::MUTE));
            }
            if let Some(trouble) = state.ports.troubles.first() {
                ui.label(RichText::new(trouble).color(theme::RECORD));
            }
            ui.label(RichText::new(&session.notice).color(theme::DIM));
            if let Some(told) = &self.told {
                let colour = if told.good { theme::PLAY } else { theme::RECORD };
                ui.label(RichText::new(&told.text).color(colour));
            }
        });
    }

    fn grid(
        &mut self,
        ui: &mut Ui,
        state: &State,
        line: f32,
        wishes: &mut Vec<SongCommand>,
        commands: &mut Vec<Command>,
    ) {
        let session = &state.session;
        let bars = session.song.bars();
        let height = HEAD + line * 16.0;
        let id = ui.scope_id().with("bars");
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let (labels, _) = ui.allocate_exact_size(vec2(LABEL, height), Sense::hover());
            for channel in 0..16_u8 {
                let top = labels.top() + HEAD + line * f32::from(channel);
                let row = Rect::from_min_size(pos2(labels.left(), top), vec2(LABEL - 4.0, line - 1.0));
                let ink = if channel == self.channel { theme::LCD } else { theme::DIM };
                let number = (channel + 1).to_string();
                ui.painter().text(row.left_center(), Align2::LEFT_CENTER, number, theme::digits(11.0), ink);
                let button = Rect::from_min_max(pos2(row.left() + 22.0, row.top()), row.max);
                let name = format!("Channel {} plays on", channel + 1);
                let ports = &state.ports;
                let chosen = &ports.synths[usize::from(channel)];
                if let Some(port) =
                    port(ui, id.with(("port", channel)), button, &name, RECORDER, chosen, &ports.outputs)
                {
                    commands.push(Command::Synth { channel, port });
                }
            }
            let area =
                ScrollArea::horizontal().id_salt("bars").auto_shrink(false).max_height(height + SCROLL);
            area.show_viewport(ui, |ui, view| self.cells(ui, session, id, line, view, wishes));
        });
        debug_assert!(bars > 0);
    }

    /// The bars in view, one cell for each channel.
    fn cells(
        &mut self,
        ui: &mut Ui,
        session: &Session,
        id: Id,
        line: f32,
        view: Rect,
        wishes: &mut Vec<SongCommand>,
    ) {
        let bars = session.song.bars();
        let height = HEAD + line * 16.0;
        let (area, _) = ui.allocate_exact_size(vec2(CELL * f32::from(bars), height), Sense::hover());
        let column =
            |bar: u16| Rect::from_min_size(area.min + vec2(CELL * f32::from(bar), 0.0), vec2(CELL, height));
        let rule = ui.interact(
            Rect::from_min_size(area.min, vec2(area.width(), HEAD)),
            id.with("ruler"),
            Sense::click(),
        );
        rule.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Play from this bar"));
        if let Some(point) = rule.interact_pointer_pos().filter(|_| rule.clicked()) {
            let bar = (((point.x - area.left()) / CELL).max(0.0) as u16).min(bars - 1);
            (self.bar, self.in_notes) = (bar, false);
            wishes.push(SongCommand::Locate { tick: u32::from(bar) * TICKS_PER_BAR });
        }
        let first = (view.left() / CELL).floor().max(0.0) as u16;
        let last = ((view.right() / CELL).ceil().max(0.0) as u16).min(bars);
        for bar in first..last {
            let chosen = bar == self.bar;
            let ink = match bar % 4 {
                _ if chosen => theme::LCD,
                0 => theme::DIM,
                _ => theme::FAINT,
            };
            let at = pos2(column(bar).center().x, area.top() + HEAD / 2.0);
            ui.painter().text(at, Align2::CENTER_CENTER, (bar + 1).to_string(), theme::digits(10.0), ink);
            for channel in 0..16_u8 {
                let top = area.top() + HEAD + line * f32::from(channel);
                let rect = Rect::from_min_size(pos2(column(bar).left(), top), vec2(CELL - 1.0, line - 1.0));
                let cell = self
                    .counts
                    .bars
                    .get(usize::from(bar))
                    .map_or(Cell::default(), |bar| bar[usize::from(channel)]);
                let here = chosen && channel == self.channel;
                let response = ui.interact(rect, id.with((channel, bar)), Sense::click());
                response.widget_info(|| {
                    WidgetInfo::selected(Role::Button, true, here, cell_name(channel, bar, cell))
                });
                let painter = ui.painter();
                let fill = match () {
                    () if response.hovered() => theme::BUTTON_HOVER,
                    () if chosen || channel == self.channel => theme::BUTTON,
                    () => theme::STRIP,
                };
                painter.rect_filled(rect, 0, fill);
                if cell.notes > 0 {
                    let strength = 0.35 + 0.65 * f32::from(cell.notes.min(12)) / 12.0;
                    painter.rect_filled(rect.shrink(2.0), 2, theme::LCD_DIM.gamma_multiply(strength));
                    let text = cell.notes.to_string();
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        text,
                        theme::digits(10.0),
                        theme::TEXT,
                    );
                } else if cell.sounding {
                    let line = Rect::from_center_size(rect.center(), vec2(rect.width() - 4.0, 2.0));
                    painter.rect_filled(line, 0, theme::LCD_DIM.gamma_multiply(0.5));
                } else if cell.others {
                    painter.circle_filled(rect.center(), 2.0, theme::LCD_DIM);
                }
                if here {
                    let colour = if self.in_notes { theme::LCD_DIM } else { theme::TEXT };
                    painter.rect_stroke(rect, 0, Stroke::new(1.5, colour), StrokeKind::Inside);
                }
                widgets::focus_ring(ui, &response, rect);
                if response.clicked() {
                    (self.channel, self.bar) = (channel, bar);
                    self.in_notes = response.double_clicked();
                }
                response.on_hover_text(cell_name(channel, bar, cell));
            }
        }
        let x = area.left() + session.position as f32 / TICKS_PER_BAR as f32 * CELL;
        ui.painter().vline(x, area.y_range(), Stroke::new(1.0, theme::PLAY));
        if mem::take(&mut self.reveal) {
            ui.scroll_to_rect(column(self.bar).expand2(vec2(CELL, 0.0)), None);
        }
        let playing = (session.position / TICKS_PER_BAR) as u16;
        if session.playback == Playback::Playing && playing != self.followed {
            ui.scroll_to_rect(column(playing).expand2(vec2(CELL, 0.0)), None);
        }
        self.followed = playing;
    }
}

fn play_or_stop(session: &Session) -> SongCommand {
    if session.playback == Playback::Stopped { SongCommand::Play } else { SongCommand::Stop }
}

/// A button that shows a MIDI port and opens the list of them. Returns the
/// new choice. `none` is what it says without one.
pub fn port(
    ui: &mut Ui,
    id: Id,
    rect: Rect,
    name: &str,
    none: &str,
    chosen: &Option<String>,
    there: &[String],
) -> Option<Option<String>> {
    let response = ui.interact(rect, id, Sense::click());
    let missing = chosen.as_ref().is_some_and(|port| !there.contains(port));
    let text = chosen.as_deref().unwrap_or(none);
    let label = format!("{name}: {text}{}", if missing { ", not plugged in" } else { "" });
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, &label));
    let fill = if response.hovered() { theme::BUTTON_HOVER } else { theme::BUTTON };
    let ink = match chosen {
        Some(_) if missing => theme::MUTE,
        Some(_) => theme::TEXT,
        None => theme::DIM,
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, theme::ROUND, fill);
    let size = if rect.height() < 18.0 { 10.0 } else { 11.5 };
    painter.text(rect.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER, text, theme::text(size), ink);
    widgets::focus_ring(ui, &response, rect);
    let mut wanted = None;
    Popup::menu(&response).show(|ui| {
        if ui.selectable_label(chosen.is_none(), none).clicked() {
            wanted = Some(None);
            ui.close();
        }
        // One that is chosen and not there can still be seen, and chosen away.
        let gone = chosen.iter().filter(|_| missing);
        for port in there.iter().chain(gone) {
            if ui.selectable_label(chosen.as_ref() == Some(port), port).clicked() {
                wanted = Some(Some(port.clone()));
                ui.close();
            }
        }
        if there.is_empty() {
            ui.label(RichText::new("No other MIDI port is plugged in.").color(theme::DIM));
        }
    });
    response.on_hover_text(label);
    wanted.filter(|port| port != chosen)
}
