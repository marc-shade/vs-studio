# VS Studio for Linux, plan 3: audio page and sequencer

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everything the Atari's AUDIO, ARRANGE and EDIT pages do, with separate ports for synthesizers, in the window and in `vsctl`.

**Architecture:** Audio requests become a further kind of question in the engine's queue, at most one at a time, with their own time limits. The song and its editing are plain data in `vs-engine::song`; a sequencer inside the engine follows the transport and puts out notes beside the recorder's messages. `vs-link` sends those to the port chosen for each channel.

**Tech Stack:** as plans 1 and 2.

**Spec:** docs/superpowers/specs/2026-12-18-linux-app-design.md

## Global Constraints

Those of plans 1 and 2, and:

- Times on the audio page are blocks of 16 samples, 0 to 268,435,455. V-Tracks are 16 x 16.
- Audio edits, renames, undo and redo only with a transport reported at rest, and with a yes (`confirmed`, `--yes`). They are sent once, never repeated. An edit without an answer is reported as "not confirmed", with the advice to look at the recorder.
- The real recorder ends every remote answer with a further `40` (complete), also after `42`, `45`, `48` and `43`; the model ends only edits that way, and waveforms with `41 00`. A late `40` must never pass for the confirmation of an edit.
- While the recorder computes a waveform it answers nothing else. The page asks in short pieces, so that the rest of the desk keeps working.
- Songs are SMF format 0, 24 ticks per quarter, 4/4, one tempo from 30 to 250, with the same bytes as the Atari's `SONG1.MID` to `SONG9.MID`. Over 4,096 events or 128 bars, or a track over 65,535 bytes, saving warns that the Atari cannot open it.
- With no synth port chosen, notes go to the recorder's port as on the Atari. A chosen port that is missing gets nothing, and nothing is sent elsewhere.
- Real recorder: audio reads only. Edits, renames, undo and redo wait for a scratch song that Marc opens.

## Review Focus

1. Stop, Pull-the-cable and Quit while notes sound: every sounding note gets its note-off, on the port it was started on. (Tasks 4, 5)
2. An edit whose answer is lost, followed by a late `40` from a position read: not confirmed. (Task 1)
3. Another song opened on the recorder while a waveform or name is being read: the old song's picture and name disappear. (Task 1)
4. Opening a broken or foreign MIDI file: the open song stays as it was, and the message says why. (Task 3)
5. A port chosen for a synth is the recorder's own, or disappears and comes back: no double opening, and it works again without a restart. (Task 5)

---

### Task 1: audio requests in protocol and engine

**Files:** Create `vs-proto/src/audio.rs`, `vs-engine/src/engine/audio.rs`; modify `engine.rs`, `state.rs`, `command.rs`; tests in `messages.rs`, `engine.rs`, `conformance.rs`; `conformance/harness.c`, `scripts.json`.

**Interfaces:** Produces
- `VTrack::new(track, take)`, text `t3v2`.
- `Edit::{Copy{from,span,to,at}, Move{..}, Insert{take,span}, Cut{take,span}, Erase{take,span}, Swap{a,b}, Undo, Redo, Rename{take,name}}`, `Edit::message(&self) -> Option<Vec<u8>>` (None when out of range), `Span { start: u32, end: u32 }`, a name has up to 16 printable characters.
- `AudioRead::{Name{take}, Events{take}, Wave{take,start,step,points}}` and `RemoteReply::parse(&[u8])`.
- `Command::{Audio(AudioRead), Edit{edit,confirmed}}`; `State::audio: Audio { names, events, wave: Option<Wave>, edit: Option<EditState> }`.

- [x] Test: each message equals the one built from Roland's table; limits and empty spans give `None`.
- [x] Test: name, count and waveform on a bench that closes answers with `40` and on one that does not.
- [x] Test: lost packet, wrong take, wrong packet number, error codes 1, 2, 3, 4 and 5; nothing but the waveform is shown as partly read.
- [x] Test: edit refused while moving or unknown; sent once; confirmed, refused, unanswered; Review Focus 2 and 3.
- [x] Conformance: the Atari's eight tools, name, rename, event count, waveform, Now.
- [x] Gates, commit.

### Task 2: audio page, `vsctl audio`

**Files:** Create `vs-studio/src/audio.rs`; modify `console.rs`, `vsctl/src/main.rs`; tests `window.rs`, `exit_codes.rs`.

- [x] The page has source and destination V-Track, name with rename, event count, a waveform over the whole width (peaks in dB, from the recorder), Start, End and To as handles on it, as numbers and from the recorder's position, and the eight tools with a question that says in words what will happen.
- [x] Waveform zoom and scroll with wheel and drag; only what is in view is read.
- [x] `vsctl audio show t1v1` (name and count), `audio wave t1v1 START END`, `audio copy t1v1 0 2000 t2v1 0 --yes`, `audio undo --yes`, `audio rename t1v1 "Guitar" --yes`.
- [x] Window tests drive every tool; pictures at 1000 and 1600 points. Gates, commit.

### Task 3: song data and files

**Files:** Create `vs-engine/src/song.rs`, `vs-link/src/songs.rs`; tests `vs-engine/tests/song.rs`.

**Interfaces:** Produces
- As built: `Event { tick, status, a, b }`, `Song` with `to_midi() -> Vec<u8>`, `from_midi(&[u8]) -> Result<Opened, SongError>` (`Opened { song, own, changes }`), `too_big_for_atari()`, `notes(channel, from, to) -> Vec<Note>`, `copy_bar(bar) -> Clip`, `is_bar_empty(bar)`, `TICKS_PER_BAR` 96. Changes go through `SongCommand`. Files of other programs with another division are read with their events moved to the nearest tick, and `changes` says how many.

- [x] Test: files written by the Atari code read back equal and are written with the same bytes (conformance op `song`).
- [x] Test: format 1, other divisions, text events and notes of any channel from other programs are read where that keeps every note in place, and refused with a reason where not.
- [x] Test: toggling, copying and pasting equal the Atari's on random songs.
- [x] Files: list, save through a temporary file with `.BAK`, load. Gates, commit.

### Task 4: the sequencer

**Files:** Create `vs-engine/src/engine/sequencer.rs`; modify `engine.rs`, `state.rs`, `command.rs`; tests `vs-engine/tests/sequencer.rs`, `conformance.rs`.

**Interfaces:** As built: `Engine::played(&mut self) -> Vec<Played>` (`Played { channel, message, synth_only, from_keyboard }`), `Engine::next_due(&self) -> Option<Duration>`, `Engine::keyboard(&mut self, bytes, now)`, `Engine::silence()`, `Command::Song(SongCommand)` with `New, Open, Saved, Tempo, Bars, Loop, Moves, Capture, Clock, Locate, Play, Stop, Notes, Paste, ClearBar, Undo, Redo`; `State::session`; `Command::{Keyboard, Synth}` and `State::ports`.

Different from the Atari on purpose: mixer moves of a song go through the engine's own changes, so of several that come due together the last one is sent; a song that ends while the recorder records does not grow by a bar, it ends and the recording goes on; a song also ends when the recorder is seen to stop without a MIDI Stop.

- [x] Play, Stop, Record, Zero and the recorder's own Start, Continue, Stop, Clock and Song Position move the song as on the Atari, with internal and MIDI clock.
- [x] Overdub of keyboard notes and mixer moves; the song grows by a bar while recording; loop.
- [x] Controllers that the recorder takes as mixer moves are played to the recorder, all others to the channel's port; from a separate keyboard port such controllers are not captured.
- [x] Review Focus 1. Timing test: 10 minutes at 137 BPM drift by less than a millisecond in engine time.
- [x] Conformance for transport with a song, both clocks and capture. Gates, commit.

### Task 5: synth ports

**Files:** Create `vs-link/src/{settings,synths}.rs`; modify `worker.rs`, `port.rs`; tests `vs-link/tests/`.

- [x] Settings in `$XDG_CONFIG_HOME/vs-studio/settings.json`: keyboard port and an output port per channel, by name.
- [x] The worker wakes when the next note is due; measured jitter on this computer goes to the README.
- [x] Review Focus 1 and 5, with pipes as ports. Gates, commit.

### Task 6: ARRANGE page

**Files:** Create `vs-studio/src/{arrange,notes}.rs`; tests `window.rs`.

- [x] 16 channels by bars with note counts; double-click or Enter opens the bar in the note editor below: a piano roll of the bar with velocity and length; copy and paste bar; play position; tempo, bars, loop, clock, capture; new, open, save with a question when changes would be lost; port choice per channel.
- [x] Keyboard reaches everything. Pictures at 1000, 1600, 2560 points. Gates, commit.

Reviewed by Codex (28 findings) and agy (12) after the page was built; the fixes and their tests are one commit.

### Task 7: check and hand over

- [x] Recorder: name, count, waveform of real takes (HARDWARE.md, a2b146b).
- [x] Playing a song with the transport only after Marc agrees to playback on it (agreed and done 2026-12-19; it found that the recorder gives no position while it plays, fixed, HARDWARE.md).
- [x] README, HARDWARE.md, independent review, install.
