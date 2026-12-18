# VS Studio for Linux, plan 1: engine, vsctl and mixer window

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Operate transport and the 26-strip mixer of a real VS-1680 from a Linux window and from a command line, with the Atari C program as the protocol reference.

**Architecture:** `vs-proto` turns bytes into typed messages. `vs-engine` holds recorder state and decides what to send, with time passed in. `vs-link` owns the MIDI port on one thread and serves a Unix socket. `vsctl` and the egui app are clients of that thread.

**Tech Stack:** Rust 1.99.0 (edition 2024), midir 0.11, eframe/egui/egui_kittest 0.38, clap 4, serde/serde_json, crossbeam-channel, arc-swap. Host gcc for the Atari reference.

**Spec:** docs/superpowers/specs/2026-12-18-linux-app-design.md

Later plans: 2 strip detail, effects, routing, takes. 3 audio page and sequencer. 4 session, gamepad, packaging.

## Global Constraints

- No Atari source file changes; `VSTUDIO.PRG` stays identical. New files only in `conformance/` and `linux/`, plus `.gitignore`.
- Wire device ID = displayed ID minus one; default displayed 17.
- 30 ms between DT1 writes; one outstanding read; read timeout 1.5 s, three attempts.
- Recorder values are Unknown, Reported or Sent; a Sent value is read back once after 300 ms without change.
- Connecting sends reads only. Record needs confirmation in the window and `--yes` in `vsctl`.
- Socket `$XDG_RUNTIME_DIR/vs-studio/control.sock`, directory 0700, socket 0600, JSON lines. No network listener.
- Real recorder: change a setting only after reading it, then restore and confirm. No record, audio edit, rename or locator store without Marc's scratch song.
- Commits are signed by the agent key; nothing is pushed.

## Review Focus

1. USB cable pulled during a fader drag: no crash, state turns Unknown, the link returns by itself and nothing queued before the loss is sent afterwards. (Task 4)
2. Recorder silent or SysEx off: reads stop after three attempts and the window says what to check. (Task 3)
3. Meter data arriving with broken running status: an implausible strip or level is dropped, not drawn. (Task 2)
4. A second program or second window already owns the port: a clear message, no second writer. (Task 4)
5. Fast fader drag: intermediate values are merged, the final value is always sent, and an older reply does not pull the fader back. (Task 3)

---

### Task 1: Atari reference harness

**Files:** Create `conformance/harness.c`, `conformance/build.py`, `conformance/scripts.json`, `conformance/expected.json`.

**Interfaces:** Produces `expected.json`: a list of `{name, op, args, replies, sent, values}`; `sent` is a list of hex strings, `values` maps `"block bank offset"` to a number.

- [ ] Link the ten unchanged C files (`studio_ui.c` with `main` renamed by `-Dmain=atari_main`) against stubs for screen, GEMDOS, `midi_write`, `studio_midi_read`, `studio_tick` and joystick.
- [ ] `harness` reads one operation per line (`cc CH CC V`, `transport N`, `locate0`, `recall N`, `store N`, `read A B C N`, `write A B C HEX`, `rx HEX`, `click DESK X Y`, `tick N`) and prints each message as hex plus mixer values on `dump`.
- [ ] `build.py` compiles in a temporary folder, runs every script and writes `expected.json`; `build.py --check` exits 1 when the result differs from the committed file.
- [ ] Scripts: every transport command; track and input level, pan; arm, mute and return to play from a click; recall and store of slots 1 and 8; RQ1 and DT1 with checksums; DT1 replies for status, level, pan; a bad checksum, wrong device and truncated frame that must change nothing; running status; a clock byte inside a SysEx frame; meter messages valid and invalid.
- [ ] Verify: `python3 conformance/build.py --check` exits 0. Change one expected byte in a copy and confirm it exits 1.
- [ ] Commit.

### Task 2: `vs-proto`

**Files:** Create `linux/Cargo.toml`, `linux/rust-toolchain.toml`, `linux/crates/vs-proto/src/{lib,addr,message,mixer,time}.rs`, `linux/crates/vs-proto/tests/conformance.rs`.

**Interfaces:** Produces
- `Addr::new(a: u8, b: u8, c: u8)`, `Addr::offset(self, n: u16) -> Addr`, `Addr::bytes(self) -> [u8; 3]`
- `Parser::feed(&mut self, byte: u8) -> Option<Incoming>`; `enum Incoming { Channel { status: u8, a: u8, b: u8 }, SongPosition(u16), QuarterFrame(u8), Clock, Start, Continue, Stop, SysEx(Vec<u8>) }`
- `decode(device: u8, frame: &[u8]) -> Option<Reply>`; `enum Reply { Data { addr: Addr, data: Vec<u8> }, Remote(Vec<u8>), Identity(Identity), Timecode(Timecode) }`
- `rq1(device, Addr, count: u16)`, `dt1(device, Addr, &[u8])`, `remote(device, &[u8])`, `identity_request(Option<u8>)`, `mmc(device, Mmc)`, all `-> Vec<u8>`
- `enum Mmc { Stop, Play, Forward, Rewind, Record, PunchOut, LocateZero, Recall(u8), Store(u8) }`
- `enum Strip { Track(u8), Input(u8) }`; `enum Param { Level, Pan, Status, Mute, Solo, Phase, FaderGroup }`; `Strip::address(Param) -> Option<Addr>`, `Strip::cc(Param) -> Option<(u8, u8)>`, `Strip::locate(Addr) -> Option<(Strip, Param)>`
- `enum TrackStatus { Mute, Play, Arm, Source }`, `TrackStatus::from_register(u8) -> Option<Self>`
- `meter_db(code: u8) -> Option<f32>` for codes 0 to 54; `level_db(value: u8) -> &'static str` for 0, 100 and 127 only
- `Mtc::piece(&mut self, u8) -> Option<Timecode>`

- [ ] Tests first: `conformance.rs` builds the message for each Task 1 operation and compares with `sent`, and feeds `replies` and compares decoded values. Unit tests: `rq1(0x10, Addr::new(2,0,0), 32)` equals `F0 41 10 00 0E 11 02 00 00 00 00 20 5E F7`; the identity reply captured on 2026-12-18 decodes as VS-1680, device 0x10; the captured 32-byte DT1 reply decodes to 16 times Play and 16 times V-Track 0; a SysEx over 64 KiB is dropped and the parser recovers; forward and reverse MTC.
- [ ] Implement; `cargo test -p vs-proto` passes; `cargo clippy -- -D warnings` clean. Commit.

### Task 3: `vs-engine`

**Files:** Create `linux/crates/vs-engine/src/{lib,state,queue,command}.rs`, `linux/crates/vs-engine/tests/{engine,conformance}.rs`.

**Interfaces:** Produces
- `Engine::new(device: u8)`, `receive(&mut self, bytes: &[u8], now: Duration)`, `command(&mut self, Command, now: Duration) -> Result<(), Refusal>`, `poll(&mut self, now: Duration) -> Vec<Vec<u8>>`, `lost(&mut self)`, `state(&self) -> &State`
- `enum Command { Identify, ReadMixer, Set { strip, param, value: u8 }, Track { track: u8, status: TrackStatus }, Transport(Mmc), Meters(bool), Device(u8) }` (serde, tag `cmd`)
- `enum Value { Unknown, Reported(u8), Sent(u8) }`
- `State { link: Link, identity: Option<Identity>, strips: [[Value; 7]; 26], meters: [Option<u8>; 26], meters_on: Value, timecode: Option<Timecode>, song: Option<String>, moving: Motion, notice: String }` (serde)
- `enum Motion { Unknown, Stopped, Playing, Recording, Shuttling }`

- [ ] Tests first, with a scripted clock: connecting sends only RQ1 and identity messages; 100 level changes in 50 ms send the last value and no more than one message per 5 ms per strip; a reply requested before the newest change does not replace it; a Sent value is read back once after 300 ms and becomes Reported; a silent recorder gets exactly three attempts per read, then `link` is `Silent` and the notice names SysEx Rx/Tx and Device ID; `lost()` clears the queue and every value; MIDI Stop sets `Stopped`; Arm is refused for inputs; the operations in `expected.json` send identical bytes.
- [ ] Implement; all tests pass; clippy clean. Commit.

### Task 4: `vs-link` and `vsctl`

**Files:** Create `linux/crates/vs-link/src/{lib,port,pipe,worker,socket}.rs`, `linux/crates/vsctl/src/main.rs`, `linux/crates/vs-link/tests/virtual_recorder.rs`, `conformance/recorder_pipe.py`.

**Interfaces:** Consumes `Engine`. Produces
- `Link::start(Target) -> Result<Link, LinkError>`; `enum Target { Auto, Named(String), Pipes { rx: PathBuf, tx: PathBuf } }`; `Link::state(&self) -> Arc<State>`; `Link::send(&self, Command) -> Result<(), Refusal>`; `LinkError::{InUse, NoPort, ...}` with readable text
- `Client::connect() -> Option<Client>` with the same `state` and `send`
- `recorder_pipe.py --rx PATH --tx PATH [--sync Clock|MTC] [--meter-wav FILE] [--input-wav FILE]`: the existing `Recorder` model on two named pipes, no Hatari and no Tk
- `vsctl [--port NAME] [--json] status | watch | identify | read | set STRIP PARAM VALUE | arm N | play N | mute N | transport play|stop|rewind|forward|zero|record|out | recall N | meters on|off`; strips are `t1`..`t16`, `i1`..`i10`; `transport record` needs `--yes`; exit code 0 only when the recorder confirmed the change

- [ ] Tests first against `recorder_pipe.py`: connect, read 26 strips, set a level and see it Reported, arm, play with the timecode advancing, stop, meters from a WAV; kill and restart the recorder process and see Unknown, then values again with no stale write; a second `Link` fails with `InUse`; socket modes are 0700 and 0600; a malformed socket line gets an error reply and the link stays up.
- [ ] Implement with an exclusive lock file beside the socket, reconnect once per second, engine poll every 2 ms while busy and 20 ms when idle.
- [ ] Verify on the real VS-1680: `vsctl status`, then change track 16 pan by one, confirm, restore, confirm. Record the results in `linux/HARDWARE.md`.
- [ ] Commit.

### Task 5: window with transport and mixer

**Files:** Create `linux/crates/vs-studio/src/{main,app,theme,transport,mixer,widgets}.rs`, `linux/crates/vs-studio/tests/window.rs`.

**Interfaces:** Consumes `Link` or `Client` through `trait Desk { fn state(&self) -> Arc<State>; fn send(&self, Command) -> Result<(), Refusal>; }`.

- [ ] Tests first with `egui_kittest` and a recording `Desk`: dragging the track 3 fader sends Level commands ending at the released value; double-click sends 100; Shift-drag moves a quarter as far; the wheel sends one step; Arm on an armed track sends Play; inputs have no Arm button; Record sends nothing until confirmed and Esc cancels; Unknown shows `--` and its fader cannot be dragged before a read; keys Z W F P S R O match the Atari; every control has an accessible name.
- [ ] Implement: fixed transport bar with timecode, song and link state; 16 track strips and 10 input strips, all visible at 1600 px wide and scrolling below that; meters with peak hold; notice line. Repaint only on change or while meters move.
- [ ] Review screenshots at 1x and 2x, with live, unknown and disconnected states.
- [ ] Measure with 26 moving meters and when idle: frame rate, CPU of one core, drag-to-send time. Targets 60 fps, under 5 percent idle, under 10 ms.
- [ ] Verify on the real VS-1680 from the window: meters, one fader move restored. Commit.

### Task 6: finish

- [ ] `linux/README.md`: build, run, recorder settings, `vsctl` examples, Gaps / not covered. Desktop entry and icon with a per-user install script.
- [ ] Full gates: `cargo test`, `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`, `conformance/build.py --check`, `test_vs_edits.py`, unchanged `VSTUDIO.PRG`.
- [ ] One fresh review of the whole branch; fix what it confirms. Commit.
