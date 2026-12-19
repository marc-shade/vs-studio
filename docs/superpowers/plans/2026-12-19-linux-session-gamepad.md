# VS Studio for Linux, plan 4: session, locators, mix snapshot, gamepad

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** What the Atari's Session, Songs, MIDI setup and Joystick pages do and the Linux port lacks: storing locators, the recorder's MIDI setup with the sync generator, song title and song count, the mix snapshot `VSMIX.SYX`, and a gamepad.

**Architecture:** Each of these is a further command with its own values in the engine's state, asked through the same queue as everything else. The window gets a SESSION page; `vsctl` gets a command for each. The gamepad is read from the kernel's joystick device by a thread of the window and turned into the same wishes as keys.

**Tech Stack:** as plans 1 to 3. No new dependency: `/dev/input/js*` is read with the standard library.

**Spec:** docs/superpowers/specs/2026-12-18-linux-app-design.md

## Global Constraints

Those of plans 1 to 3, and:

- Storing a locator, renaming the recorder's song, recalling a mix and changing the sync generator ask first (`confirmed`, `--yes`). A locator store cannot be confirmed by the recorder: exit code 3, as recall.
- The sync generator and the song title change only while the transport is at rest and the song does not play. Both are read back and only then reported as done.
- A title is 12 characters from space to `~`, padded with spaces. It is written only when a fresh read shows the title that the user saw.
- `VSMIX.SYX` is 54 bytes: two DT1 messages of 16 values, levels at `02 06 20` and pans at `02 06 60`, with the device ID. A file with another device ID, a wrong checksum, a value over 127 or a pan of 0 is refused. Byte for byte as the Atari writes it.
- `JOYMAP.CFG` is `[1,up,down,left,right,fire]` with the Atari's action numbers, ended by CR LF. Fire cannot be "Page direction".
- Real recorder: reads only (setup, title, count, identity). Locator stores, renames, the sync generator and a mix recall wait for Marc.

## Review Focus

1. A rename whose read-back shows another title: reported as failed, with the title the recorder has. (Task 2)
2. A mix file from another recorder or a damaged one: nothing is sent. (Task 3)
3. A sync change while the song or the recorder runs, or before the setup was read: refused, nothing sent. (Task 2)
4. A gamepad that is unplugged and plugged in again, or sends a button the map does not know: the window goes on. (Task 5)
5. Record from the gamepad: asks as the key does, never starts by itself. (Task 5)

---

### Task 1: locator store

**Files:** modify `vs-engine/src/{command,engine}.rs`, `vsctl/src/main.rs`; tests `vs-engine/tests/engine.rs`, `vsctl/tests/exit_codes.rs`.

**Interfaces:** the engine has it since plan 1: `Command::Transport { action: Mmc::Store(0..=7), confirmed: true }`, refused without `confirmed` and for locator 8 (`tests/engine.rs`), bytes as the Atari's (conformance `store`). New: `vsctl store N --yes`, N from 1 to 8, exit 3.

- [x] `vsctl store`: on the model a stored place comes back with `recall`, and the locator beside it is untouched. Gates, commit.

### Task 2: MIDI setup, sync generator, song title and count

**Files:** `vs-proto/src/setup.rs` (addresses, texts, `title_bytes`, `song_count`), `vs-engine/src/engine/session.rs`; `engine.rs`, `state.rs`, `command.rs`; tests `vs-engine/tests/session.rs`, model in `tests/common/mod.rs`.

**Interfaces (as built):**
- `State::setup: [Value; 7]` read with `state.setup(Setup::Sync)`; registers `00 00 13..16`, `00 00 1D`, `00 06 4A`, `00 00 20`; a value over the field's maximum is unknown.
- `Command::ReadSetup`; `Command::Sync { generator: SyncGen, confirmed }` with `SyncGen::{Mtc = 1, Clock = 2}`: refused with `NotStopped`, `SongPlays`, `SetupUnread`, `Busy`; written once, read back after 300 ms.
- `State::songs: Option<u16>` from `01 00 22`, two bytes, valid from 1 to 200; read with the title.
- `Command::ReadSong`; `Command::RenameSong { from, title, confirmed }`: reads the title in a question asked after the command, compares with `from`, writes 12 bytes at `01 00 00`, reads back after 300 ms.
- One change at a time: `State::task: Option<Task { number, kind, status }>` with `TaskStatus::{Running, Confirmed, Different, NotSent, Unanswered}`; `number` is the command's number.

- [x] Tests: setup read fills the seven values; an out-of-range value stays unknown; sync refused in each case; sync written and confirmed; a different read-back is reported.
- [x] Tests: rename confirmed; title changed meanwhile, so nothing written; read-back differs; no answer; bad characters and long titles refused; count read; an answer that was on its way when the command came decides nothing.
- [x] Conformance: the Atari's reads and writes for these (ops `setup`, `song_menu`, `session_click`, `session_type`) equal the engine's: 8 cases. Gates, commit.

### Task 3: mix snapshot

**Files:** `vs-proto/src/setup.rs` (`Mix`), `vs-link/src/files.rs` (`MixFiles`), `vs-engine` (`Command::RecallMix`), `conformance/harness.c` (`snapshot` op); tests `vs-link/tests/files.rs`, `vs-engine/tests/session.rs`, `conformance.rs`.

**Interfaces (as built):**
- `Mix { levels: [u8; 16], pans: [u8; 16] }` with `encode(device) -> Vec<u8>` (54 bytes, the Atari's `VSMIX.SYX`) and `decode(bytes, device) -> Result<Mix, MixError>`.
- `MixFiles::{open, names, save, save_before_recall, load, read}`: mixes by name in `mixes/NAME.syx` of the data folder, the replaced one as `NAME.bak`, the mix from before each recall as "Before recall N". This is more than the Atari's one `VSMIX.SYX`, which `read` takes from any path.
- `Command::RecallMix { mix, confirmed }`: the file's two messages 30 ms apart, then both rows read back; pending fader and pan changes of the tracks are dropped; ends in `State::task` as above.

- [x] Tests: file bytes equal the Atari's for 4 mixes (conformance op `snapshot` with `file VSMIX.SYX`); each kind of bad file refused with its reason.
- [x] Tests: recall sends the Atari's two messages, confirms by read-back, reports a difference; refused without `confirmed`, while recording, with bad values; an answer from before the mix never shows as a level. Gates, commit.

### Task 4: SESSION page and `vsctl`

**Files:** create `vs-studio/src/session.rs`; modify `console.rs`, `vsctl/src/main.rs`; tests `window.rs`, `exit_codes.rs`.

- [x] Page, key `7`: recorder (model, device ID, Identify), the setup's seven values with Read, sync MTC / MIDI clock, song title with Rename and count, the guide for a new song on the recorder (count before and now), locators 1 to 8 recall and store, Capture mix and Recall mix, Read mixer. Every write asks first.
- [x] `vsctl recorder` (setup, title, count), `vsctl recorder rename TITLE --yes`, `vsctl sync mtc|clock --yes`, `vsctl mix list`, `vsctl mix save NAME`, `vsctl mix restore NAME --yes`.
- [x] Pictures at 1000, 1600 and 2560 points. Gates, commit.

### Task 5: gamepad

**Files:** create `vs-studio/src/gamepad.rs`; modify `console.rs`, `session.rs`, `vs-link/src/files.rs` (`JoyMap`); tests `window.rs`, unit tests with a pipe as device.

**As built:** `Action`, `Input`, `JoyMap` and its `load` rule are in `vs-proto/src/joymap.rs`, so that `vs-engine/tests/conformance.rs` compares them with the Atari's `studio_joystick.c` (31 recorded cases, harness ops `joy` and `joy_bak`); `vs-link` has `JoyFile`. `Pad::poll()` is called once a frame and reads without waiting; two threads wake a sleeping window, one for what an open device sends and one for a device that appears. The first axes of the stick and the hat come from the kernel's `capabilities/abs`.

**Interfaces:** `Action` with the Atari's 24 numbers; `JoyMap([Action; 5])`, `JoyMap::PRESETS` (Studio, Mixer, Transport, Locators), `decode`/`encode` in the Atari's format; `Pad::open(path)` reads 8-byte joystick events: hat or left stick over half its range gives Up, Down, Left, Right, button 0 gives Fire.

- [x] Tests: the four presets, encode and decode with the Atari's rules, every action gives the wish its key gives, Record asks, an unknown button does nothing, a device that ends is opened again when it is back.
- [x] Session page: presets, the five inputs, the actions, Save. Gates, commit.

### Task 6: check and hand over

- [x] Real recorder, reads only: setup, title, count, identity through the window and `vsctl` (HARDWARE.md, 2026-12-19; the page itself was not looked at).
- [x] README, HARDWARE.md, independent review, install.
