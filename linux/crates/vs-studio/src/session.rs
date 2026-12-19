//! The recorder itself: what answers there, its MIDI settings, the title of
//! its song, its locators, and mixes of levels and pans kept in files.
//!
//! Reads are sent at once. Whatever changes the recorder is asked about
//! first, and the recorder is read after it: [`State::task`] has the result.

use crate::{
    arrange::port,
    gamepad::Gamepad,
    theme,
    widgets::{self, Lit},
};
use egui::{
    Align2, Button, Color32, Key, Popup, RichText, Role, ScrollArea, Sense, TextEdit, Ui, WidgetInfo, vec2,
};
use vs_engine::{Command, Link, Playback, State, Task, TaskKind, TaskStatus, Value};
use vs_link::{Desk, MixFiles};
use vs_proto::{Mix, Mmc, Param, Setup, Strip, SyncGen, TITLE_LEN, title_bytes};

/// The narrowest a block is drawn.
const NARROW: f32 = 300.0;
const WIDE: f32 = 460.0;
const GAP: f32 = 8.0;
const ROW: f32 = 20.0;
/// Where the values of a block begin.
const NAMES: f32 = 132.0;
const LOCATORS: u8 = 8;

/// What is asked before the recorder is changed.
enum Asking {
    Sync(SyncGen),
    /// The title the song has, and the one it gets.
    Rename(String, String),
    /// A locator, from 0.
    Store(u8),
    /// A saved mix, its name, and the values it was asked about: see [`State::epoch`].
    Recall(String, Mix, u64),
}

/// A recall after its yes. The mix from now is read first, and kept as it was read.
struct Recall {
    mix: Mix,
    epoch: u64,
    /// The number of the read.
    read: u64,
}

const CHANGED: &str = "The recorder or its song changed. Nothing was recalled.";

/// The blocks of the page, in reading order.
#[derive(Clone, Copy)]
enum Block {
    Recorder,
    Settings,
    Song,
    Locators,
    Mixes,
    Surface,
    Gamepad,
}

pub struct Session {
    files: Result<MixFiles, String>,
    /// The name a mix is saved under.
    name: String,
    /// The new title, while one is typed.
    title: Option<String>,
    /// The guide for a new song on the recorder, with the number of songs
    /// from before once the recorder said it.
    guide: Option<Option<u16>>,
    asking: Option<Asking>,
    recalling: Option<Recall>,
    /// How the last thing done here ended. False when it went wrong.
    told: Option<(bool, String)>,
    /// The number of the last change sent from here, and its result as last seen.
    sent: Option<u64>,
    own: Option<Task>,
    /// Shown for the first time since another page was.
    fresh: bool,
}

impl Default for Session {
    fn default() -> Self {
        Self::new(MixFiles::open())
    }
}

/// The levels and pans of the 16 tracks, if all of them are known.
fn mix_now(state: &State) -> Option<Mix> {
    let mut mix = Mix { levels: [0; 16], pans: [0; 16] };
    for track in 0..16 {
        let strip = state.strip(Strip::Track(track));
        mix.levels[usize::from(track)] = strip[Param::Level].get()?;
        mix.pans[usize::from(track)] = strip[Param::Pan].get()?;
    }
    Some(mix)
}

/// The same, if the recorder reported all of them since they were last changed.
fn mix_reported(state: &State) -> Option<Mix> {
    let reported = |value: Value| match value {
        Value::Reported(value) => Some(value),
        _ => None,
    };
    let mut mix = Mix { levels: [0; 16], pans: [0; 16] };
    for track in 0..16 {
        let strip = state.strip(Strip::Track(track));
        mix.levels[usize::from(track)] = reported(strip[Param::Level])?;
        mix.pans[usize::from(track)] = reported(strip[Param::Pan])?;
    }
    Some(mix)
}

/// Whether the recorder and the song stand still, as a change of the sync
/// generator or the title needs it.
fn rests(state: &State) -> bool {
    state.at_rest() && state.session.playback == Playback::Stopped
}

/// A name and its value in one line, read as one by a screen reader.
fn row(ui: &mut Ui, name: &str, value: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{name}: {value}")));
    let painter = ui.painter();
    painter.text(rect.left_center(), Align2::LEFT_CENTER, name, theme::text(12.0), theme::DIM);
    let at = rect.left_center() + vec2(NAMES, 0.0);
    let ink = if value == "--" { theme::FAINT } else { theme::TEXT };
    painter.text(at, Align2::LEFT_CENTER, value, theme::digits(13.0), ink);
}

fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::DIM).font(theme::text(12.0)));
}

/// What became of a change, in the colour of its result.
fn result(task: &Task, elsewhere: bool) -> (Color32, String) {
    let mut what = match &task.kind {
        TaskKind::Sync(generator) => format!("Sync generator {generator}"),
        TaskKind::Rename(title) => format!("Title \"{title}\""),
        TaskKind::Mix => "Mix of levels and pans".into(),
    };
    if elsewhere {
        what.push_str(", sent from elsewhere");
    }
    let (colour, how) = match task.status {
        TaskStatus::Running => (theme::LCD, "waiting for the recorder."),
        TaskStatus::Confirmed => (theme::PLAY, "confirmed by the recorder."),
        TaskStatus::Different => (theme::RECORD, "the recorder has something else."),
        TaskStatus::NotSent => (theme::MUTE, "not sent. Nothing was changed."),
        TaskStatus::Unanswered => (theme::RECORD, "no answer. It may be changed or not."),
    };
    (colour, format!("{what}: {how}"))
}

impl Session {
    pub fn new(files: Result<MixFiles, String>) -> Self {
        Self {
            files,
            name: String::new(),
            title: None,
            guide: None,
            asking: None,
            recalling: None,
            told: None,
            sent: None,
            own: None,
            fresh: true,
        }
    }

    /// Another page is shown.
    pub fn leave(&mut self) {
        self.fresh = true;
        // The page sends the recall. Later it would come at a time nobody chose.
        if self.recalling.take().is_some() {
            let text = "The page was left before the mix from now was read. Nothing was recalled.";
            self.told = Some((false, text.into()));
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, state: &State, desk: &dyn Desk, pad: &mut Gamepad) -> Vec<Command> {
        let mut commands = Vec::new();
        // As on the Atari, the page reads what it shows when it is opened.
        if self.fresh && state.link == Link::Online {
            self.fresh = false;
            commands.extend([Command::ReadSetup, Command::ReadSong]);
        }
        self.follow(state, desk);
        self.status(ui, state);
        ui.add_space(4.0);
        let room = ui.available_width();
        let count = (((room + GAP) / (NARROW + 12.0 + GAP)).floor() as usize).clamp(1, 3);
        let width = ((room + GAP) / count as f32 - GAP - 12.0).clamp(NARROW, WIDE);
        use Block::{Gamepad as Pad, Locators, Mixes, Recorder, Settings, Song, Surface};
        let columns: &[&[Block]] = match count {
            1 => &[&[Recorder, Settings, Song, Locators, Mixes, Surface, Pad]],
            2 => &[&[Recorder, Settings, Locators, Surface], &[Song, Mixes, Pad]],
            _ => &[&[Recorder, Settings, Surface], &[Song, Locators, Mixes], &[Pad]],
        };
        ScrollArea::both().auto_shrink(false).show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing = vec2(GAP, GAP);
                for column in columns {
                    ui.vertical(|ui| {
                        for block in *column {
                            match block {
                                Block::Recorder => recorder(ui, width, state, &mut commands),
                                Block::Settings => self.settings(ui, width, state, &mut commands),
                                Block::Song => self.song(ui, width, state, &mut commands),
                                Block::Locators => self.locators(ui, width, &mut commands),
                                Block::Mixes => self.mixes(ui, width, state, &mut commands),
                                Block::Surface => surface(ui, width, state, &mut commands),
                                Block::Gamepad => pad.ui(ui, width),
                            }
                        }
                    });
                }
            });
        });
        self.ask(ui, state, desk);
        commands
    }

    /// Keeps what is shown in step with the recorder.
    fn follow(&mut self, state: &State, desk: &dyn Desk) {
        // The first count that comes is the one from before.
        if self.guide == Some(None) {
            self.guide = Some(state.songs);
        }
        // The question names the song. With another one it is not the one that was read.
        if let Some(Asking::Rename(from, _)) = &self.asking
            && state.song.as_deref() != Some(from)
        {
            self.asking = None;
            self.told = Some((false, "The recorder has another song now. Nothing was renamed.".into()));
        }
        // A saved mix is asked about for the recorder and the song of then.
        if let Some(Asking::Recall(_, _, epoch)) = &self.asking
            && *epoch != state.epoch
        {
            self.asking = None;
            self.told = Some((false, CHANGED.into()));
        }
        if let Some(task) = state.task.as_ref().filter(|task| Some(task.number) == self.sent) {
            self.own = Some(task.clone());
        }
        self.recall(state, desk);
    }

    /// Once the mix from now is read: keeps it, and then sends the recall.
    fn recall(&mut self, state: &State, desk: &dyn Desk) {
        let Some(recall) = &self.recalling else { return };
        if recall.epoch != state.epoch {
            self.recalling = None;
            self.told = Some((false, CHANGED.into()));
            return;
        }
        if state.commands < recall.read || state.reading {
            return;
        }
        let Some(Recall { mix, .. }) = self.recalling.take() else { return };
        self.told = Some(match self.send_recall(mix, state, desk) {
            Ok(text) => (true, text),
            Err(why) => (false, why),
        });
    }

    /// Nothing is sent before the mix from now is safe on disk.
    fn send_recall(&mut self, mix: Mix, state: &State, desk: &dyn Desk) -> Result<String, String> {
        let now = mix_reported(state)
            .ok_or("The recorder did not report all levels and pans. Nothing was recalled.")?;
        let before = self.files.as_ref()?.save_before_recall(&now, state.device)?;
        self.sent = Some(desk.send(Command::RecallMix { mix, confirmed: true }).map_err(|e| e.to_string())?);
        self.own = None;
        Ok(format!("The mix from before is saved as \"{before}\"."))
    }

    /// One line on top: what the recorder made of the last change, and how
    /// what was done here ended. Neither hides the other. A later change from
    /// elsewhere is told apart, so that its result does not pass for the one of this page.
    fn status(&self, ui: &mut Ui, state: &State) {
        let (own, elsewhere) = match (&state.task, self.sent) {
            (task, None) => (task.as_ref(), None),
            (Some(task), Some(sent)) if task.number == sent => (Some(task), None),
            (Some(task), Some(sent)) if task.number > sent => (self.own.as_ref(), Some(task)),
            (_, Some(_)) => (self.own.as_ref(), None),
        };
        ui.horizontal_wrapped(|ui| {
            ui.set_min_height(22.0);
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some(task) = own {
                let (colour, text) = result(task, false);
                ui.label(RichText::new(text).color(colour));
            }
            match &self.told {
                Some((good, text)) => {
                    ui.label(RichText::new(text).color(if *good { theme::PLAY } else { theme::RECORD }));
                }
                None if state.task.is_none() => {
                    let text = "Every change of the recorder is asked about first and read back after.";
                    ui.label(RichText::new(text).color(theme::DIM));
                }
                None => {}
            }
            if let Some(task) = elsewhere {
                let (colour, text) = result(task, true);
                ui.label(RichText::new(text).color(colour));
            }
        });
    }

    fn settings(&mut self, ui: &mut Ui, width: f32, state: &State, commands: &mut Vec<Command>) {
        widgets::group(ui, "MIDI SETTINGS OF THE RECORDER", width, 0.0, |ui| {
            for setting in Setup::ALL {
                let value = match state.setup(setting) {
                    Value::Reported(value) => setting.text(value),
                    _ => "--".into(),
                };
                row(ui, setting.name(), &value);
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui.button("Read settings").clicked() {
                    commands.push(Command::ReadSetup);
                }
                ui.add_space(6.0);
                let now = state.setup(Setup::Sync);
                for generator in [SyncGen::Mtc, SyncGen::Clock] {
                    // Only a value the recorder reported is replaced.
                    let lit = match now {
                        Value::Reported(value) => Lit::Shown(value == generator as u8),
                        _ => Lit::Unknown,
                    };
                    let (text, name) = (generator.to_string(), format!("Send {generator}"));
                    let size = vec2(if generator == SyncGen::Mtc { 52.0 } else { 86.0 }, ROW + 2.0);
                    if widgets::lamp(ui, size, &text, &name, lit, theme::LCD).clicked() && !lit.is_on() {
                        self.asking = Some(Asking::Sync(generator));
                    }
                }
            });
            hint(ui, "The sync generator is changed here, while the recorder stands still.");
            hint(ui, "The other settings are made on the recorder's MIDI menu.");
        });
    }

    fn song(&mut self, ui: &mut Ui, width: f32, state: &State, commands: &mut Vec<Command>) {
        widgets::group(ui, "SONG ON THE RECORDER", width, 0.0, |ui| {
            row(ui, "Title", state.song.as_deref().unwrap_or("--"));
            row(ui, "Songs on the disk", &state.songs.map_or("--".into(), |count| count.to_string()));
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if ui.button("Read song").clicked() {
                    commands.push(Command::ReadSong);
                }
                let rename = ui.add_enabled(
                    state.song.is_some(),
                    Button::new("Rename...").selected(self.title.is_some()),
                );
                if rename.clicked() {
                    self.title = if self.title.is_some() { None } else { Some(String::new()) };
                }
                if ui.add(Button::new("New song...").selected(self.guide.is_some())).clicked() {
                    self.guide = match self.guide {
                        Some(_) => None,
                        None => {
                            commands.push(Command::ReadSong);
                            Some(state.songs)
                        }
                    };
                }
            });
            self.rename(ui, state);
            if let Some(before) = self.guide {
                ui.add_space(4.0);
                hint(ui, "On the recorder: SHIFT + F1 (SONG), then F2 (NEW).");
                hint(ui, "Name and create the song there. Then press Read song here.");
                row(ui, "Songs before", &before.map_or("--".into(), |count| count.to_string()));
                if before.zip(state.songs).is_some_and(|(before, now)| now > before) {
                    let text = "The count went up. Check the title before you record.";
                    ui.label(RichText::new(text).color(theme::MUTE));
                }
            }
        });
    }

    /// The field for a new title.
    fn rename(&mut self, ui: &mut Ui, state: &State) {
        let (Some(title), Some(from)) = (&mut self.title, &state.song) else { return };
        ui.add_space(4.0);
        let mut entered = false;
        let mut left = false;
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new("New title").color(theme::DIM));
            let field = TextEdit::singleline(title).char_limit(TITLE_LEN).desired_width(130.0);
            let field = ui.add(field).labelled_by(label.id);
            entered = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            left = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape));
            entered |= ui.add_enabled(title_bytes(title).is_some(), Button::new("Write title")).clicked();
        });
        if title_bytes(title).is_none() && !title.is_empty() {
            let text = "A title has letters, digits and signs of the English keyboard, and not only spaces.";
            ui.label(RichText::new(text).color(theme::MUTE).font(theme::text(12.0)));
        } else {
            hint(ui, "Up to 12 characters. The recorder is asked before and after.");
        }
        if left {
            self.title = None;
        } else if entered && title_bytes(title).is_some() {
            self.asking = Some(Asking::Rename(from.clone(), title.trim_end().to_owned()));
        }
    }

    fn locators(&mut self, ui: &mut Ui, width: f32, commands: &mut Vec<Command>) {
        widgets::group(ui, "LOCATORS OF THE RECORDER", width, 0.0, |ui| {
            let size = vec2(((width - 60.0) / f32::from(LOCATORS) - 3.0).floor().min(40.0), ROW + 2.0);
            for store in [false, true] {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    let (rect, _) = ui.allocate_exact_size(vec2(57.0, size.y), Sense::hover());
                    let text = if store { "Store" } else { "Go to" };
                    ui.painter().text(
                        rect.left_center(),
                        Align2::LEFT_CENTER,
                        text,
                        theme::text(12.0),
                        theme::DIM,
                    );
                    for slot in 0..LOCATORS {
                        let number = (slot + 1).to_string();
                        let name = format!("{} locator {number}", if store { "Store" } else { "Recall" });
                        let colour = if store { theme::MUTE } else { theme::LCD };
                        if !widgets::lamp(ui, size, &number, &name, Lit::Shown(false), colour).clicked() {
                            continue;
                        }
                        if store {
                            self.asking = Some(Asking::Store(slot));
                        } else {
                            commands.push(Command::Transport { action: Mmc::Recall(slot), confirmed: false });
                        }
                    }
                });
            }
            hint(ui, "A locator is stored at the place where the recorder is.");
        });
    }

    fn mixes(&mut self, ui: &mut Ui, width: f32, state: &State, commands: &mut Vec<Command>) {
        widgets::group(ui, "MIXES: LEVELS AND PANS OF THE 16 TRACKS", width, 0.0, |ui| {
            let files = match &self.files {
                Ok(files) => files,
                Err(why) => {
                    ui.label(RichText::new(why).color(theme::RECORD));
                    return;
                }
            };
            let now = mix_now(state);
            ui.horizontal(|ui| {
                let label = ui.label(RichText::new("Mix name").color(theme::DIM));
                ui.add(TextEdit::singleline(&mut self.name).desired_width(150.0)).labelled_by(label.id);
            });
            let mut chosen = None;
            ui.horizontal(|ui| {
                let name = self.name.trim();
                let save = ui.add_enabled(now.is_some() && !name.is_empty(), Button::new("Save mix"));
                if let Some(mix) = now.filter(|_| save.clicked()) {
                    self.told = Some(match files.save(name, &mix, state.device) {
                        Ok(_) => (true, format!("Saved as \"{name}\".")),
                        Err(why) => (false, why),
                    });
                }
                let recall = ui.button("Recall mix...");
                Popup::menu(&recall).show(|ui| match files.names() {
                    Ok(names) if names.is_empty() => {
                        ui.label(RichText::new("No mix is saved yet.").color(theme::DIM));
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
                if ui.button("Read mixer").clicked() {
                    commands.push(Command::ReadMixer);
                }
            });
            if let Some(name) = chosen {
                match files.load(&name, state.device) {
                    Ok(mix) => self.asking = Some(Asking::Recall(name, mix, state.epoch)),
                    Err(why) => self.told = Some((false, why)),
                }
            }
            if now.is_none() {
                hint(ui, "Not all levels and pans are known. Read the mixer to save a mix.");
            } else {
                hint(ui, "A recall saves the mix from before under a name of its own.");
            }
        });
    }

    /// The question before the recorder is changed, and what a yes does.
    fn ask(&mut self, ui: &Ui, state: &State, desk: &dyn Desk) {
        let Some(asking) = &self.asking else { return };
        let still = "Stop the recorder and the song first.";
        let (title, text, yes, possible) = match asking {
            Asking::Sync(generator) => {
                let text =
                    "The recorder sends this for a sequencer to follow. Its setting is read back after.";
                (
                    format!("Send {generator}?"),
                    if rests(state) { text } else { still }.to_owned(),
                    "Change",
                    rests(state),
                )
            }
            Asking::Rename(from, title) => {
                let text = format!("The song on the recorder gets the title \"{title}\".");
                (
                    format!("Rename \"{from}\"?"),
                    if rests(state) { text } else { still.into() },
                    "Rename",
                    rests(state),
                )
            }
            Asking::Store(slot) => {
                let number = slot + 1;
                let text = format!(
                    "Locator {number} gets the place where the recorder is now. The place it held is gone."
                );
                (format!("Store locator {number}?"), text, "Store", true)
            }
            Asking::Recall(name, ..) => {
                let free = !state.record.is_on();
                let text = if free {
                    "This sets the levels and pans of the 16 tracks. The mix from now is read and saved first."
                } else {
                    "Not while the recorder records."
                };
                (format!("Recall \"{name}\"?"), text.to_owned(), "Recall", free)
            }
        };
        let Some(agreed) = widgets::question(ui, "session change", &title, &text, yes, possible) else {
            return;
        };
        let Some(asking) = self.asking.take().filter(|_| agreed) else { return };
        let closes_title = matches!(asking, Asking::Rename(..));
        match self.change(asking, desk) {
            Ok(told) => self.told = told.map(|text| (true, text)),
            Err(why) => self.told = Some((false, why)),
        }
        if closes_title && !matches!(self.told, Some((false, _))) {
            self.title = None;
        }
    }

    /// Sends what was agreed to. Returns what to tell besides the recorder's own result.
    fn change(&mut self, asking: Asking, desk: &dyn Desk) -> Result<Option<String>, String> {
        let command = match asking {
            Asking::Sync(generator) => Command::Sync { generator, confirmed: true },
            Asking::Rename(from, title) => Command::RenameSong { from, title, confirmed: true },
            Asking::Store(slot) => {
                desk.send(Command::Transport { action: Mmc::Store(slot), confirmed: true })
                    .map_err(|e| e.to_string())?;
                return Ok(None);
            }
            Asking::Recall(_, mix, epoch) => {
                // What is shown can be old. The recall goes on once the read is done.
                let read = desk.send(Command::ReadMixer).map_err(|e| e.to_string())?;
                self.recalling = Some(Recall { mix, epoch, read });
                return Ok(Some("Reading the mix from now first.".into()));
            }
        };
        self.sent = Some(desk.send(command).map_err(|e| e.to_string())?);
        self.own = None;
        Ok(None)
    }
}

/// The mixer whose faders move the recorder's.
fn surface(ui: &mut Ui, width: f32, state: &State, commands: &mut Vec<Command>) {
    widgets::group(ui, "AKAI MIDIMIX: ITS FADERS MOVE THE RECORDER'S", width, 0.0, |ui| {
        let chosen = &state.ports.surface;
        let (rect, _) = ui.allocate_exact_size(vec2(width, ROW + 4.0), Sense::hover());
        let id = ui.scope_id().with("mixer");
        if let Some(port) = port(ui, id, rect, "Mixer", "No mixer", chosen, &state.ports.inputs) {
            commands.push(Command::Surface { port });
        }
        let first = state.surface.first() + 1;
        let works = if state.surface.open { format!("{first} to {}", first + 7) } else { "--".into() };
        row(ui, "Works tracks", &works);
        let trouble =
            chosen.as_ref().and_then(|name| state.ports.troubles.iter().find(|t| t.starts_with(name)));
        if let Some(trouble) = trouble {
            ui.label(RichText::new(trouble).color(theme::RECORD).font(theme::text(12.0)));
        }
        hint(ui, "Knobs from the top: send to FX1, send to FX2, pan. BANK chooses the tracks.");
        hint(
            ui,
            "A control moves nothing until it passes the recorder's value. The mixer page shows where it stands.",
        );
        hint(ui, "Press SEND ALL on the mixer once to see where all of them are.");
    });
}

/// What answers on the port.
fn recorder(ui: &mut Ui, width: f32, state: &State, commands: &mut Vec<Command>) {
    widgets::group(ui, "RECORDER", width, 0.0, |ui| {
        let identity = state.identity;
        let model = match identity {
            Some(identity) if identity.is_vs1680() => "Roland VS-1680",
            Some(_) => "not a VS-1680",
            None => "--",
        };
        let id = |device: u8| (u16::from(device) + 1).to_string();
        let bytes = |bytes: [u8; 4]| bytes.map(|byte| format!("{byte:02X}")).join(" ");
        row(ui, "Model", model);
        row(ui, "Reply ID", &identity.map_or("--".into(), |identity| id(identity.device)));
        row(ui, "Version", &identity.map_or("--".into(), |identity| bytes(identity.version)));
        row(ui, "Sending to ID", &if state.device_known { id(state.device) } else { "--".into() });
        ui.add_space(2.0);
        if ui.button("Identify").clicked() {
            commands.push(Command::Identify);
        }
    });
}
