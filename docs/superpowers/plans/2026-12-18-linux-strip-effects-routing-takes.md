# VS Studio for Linux, plan 2: strip detail, effects, routing, takes

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Everything the Atari's EQ / AUX, EFFECTS, ROUTING and V-Track pages do, in the Linux window and in `vsctl`.

**Architecture:** The 35 further strip settings become entries of `Param`, so reading, changing, read-back, refresh and refusal work as they already do for level and pan. Routing, takes and effects get their own state beside the strips and use the same question queue. The window gains a panel for the selected strip below the desk and three pages.

**Tech Stack:** as plan 1. The effects catalogue is `vsfx.json`, included in the program at build time.

**Spec:** docs/superpowers/specs/2026-12-18-linux-app-design.md

## Global Constraints

Those of plan 1, and:

- Refused while the transport moves or its state is unknown: V-Track change, routing capture and restore, algorithm change, patch change. "Moves" means `motion != Stopped`, or `motion_reported` is false.
- Algorithm change, patch change and routing restore need a yes in the window and `--yes` in `vsctl`.
- Algorithms 0, 17, 27, 28 and 35 only on effect units 1 and 3.
- An effects parameter is written as the aligned pair of bytes that holds it, and only when both bytes were reported.
- Routing files are byte-identical to the Atari's `ROUTE1.SYX` to `ROUTE9.SYX`: 32 DT1 frames, tracks of bus 1 to 16, then inputs. A file for another Device ID is accepted and sent with the connected one; the Atari refuses it.
- Real recorder: only restorable changes. No algorithm, patch or V-Track change there before Marc opens a scratch song.

## Review Focus

1. Song changed or cable pulled halfway through a routing restore: it stops, says how many rows were confirmed, and never continues by itself. (Task 3)
2. A panel edit of the algorithm while its parameters are shown: old parameter names must not be used to write into the new algorithm. (Task 4)
3. Recorder busy: one unanswered detail read must not blank the desk. (Task 1)
4. V-Track change refused by the recorder: the grid shows the old take, not the wanted one. (Task 3)
5. A routing file that is cut off, has a wrong checksum or values above 1: refused before anything is sent. (Task 3)

---

### Task 1: strip settings in protocol and engine

**Files:** Modify `vs-proto/src/mixer.rs`, `vs-engine/src/{state,engine}.rs`, `conformance/scripts.json`, `conformance/expected.json`; tests in `vs-proto/tests/messages.rs`, `vs-engine/tests/{engine,conformance}.rs`.

**Interfaces:** Produces
- `Param` gains `EqOn, LowFreq, LowGain, MidFreq, MidGain, MidQ, HighFreq, HighGain, Send(Bus, SendPart), Insert(Unit, InsertPart)`; `Bus` is `Fx1..Fx4, Aux`; `SendPart` is `Switch, Level, Pan`; `InsertPart` is `Mode, Send, Return`; `Unit` is 0 to 3.
- `Param::ALL` holds all 42; `Param::DESK` the seven of plan 1. `Param::base`, `range` and `Strip::cc` cover the new ones; frequencies, gains, Q, send levels and pans go as CC 12 to 28 (inputs +59), the rest as DT1.
- `StripState` is an array indexed by `Param::index()`, with `get(Param) -> Value`; its JSON is a map from name (`"fx1_level"`) to value and leaves unknown ones out.
- The further settings of all strips are read in 9 runs of up to 122 bytes, in turn with the desk. The recorder answers such runs (see `linux/HARDWARE.md`), so no command for the strip in view is needed.

- [x] Test: every `Param` address equals a table copied from Roland's parameter list (track 1, track 16, input 1, input 10), and no two overlap.
- [x] Test: after connecting, all 42 groups are read; the desk is complete before the first detail read; a change on the panel shows within 6 seconds for the desk and 7.5 for the rest.
- [x] Test: an unanswered detail group leaves the link online and the desk reported.
- [x] Conformance: EQ on and off, every EQ control, all five sends with switch and pan, an insert of unit 1 and 4 for a track and an input, on the Atari's own click paths.
- [x] Run `conformance/build.py --check` and `cargo test`. Commit.

### Task 2: the selected strip in the window, `vsctl set`

**Files:** Create `vs-studio/src/detail.rs`; modify `console.rs`, `mixer.rs`, `widgets.rs`, `vsctl/src/main.rs`; test `vs-studio/tests/window.rs`, `vsctl/tests/exit_codes.rs`.

- [x] Clicking a strip's head selects it, as do the left and right arrow keys; the panel below the desk shows EQ, five sends and four inserts for it. It can be folded away.
- [x] Knobs reuse `adjust`; switches reuse `lamp`; three-way Off / Pre / Post and five-way insert modes are segmented buttons drawn from the same `Lit`.
- [x] EQ readouts show the raw value, and the unit only where Roland's manual lists the steps.
- [x] `vsctl set t3 low-gain 70`, `set i2 fx1-switch post`; `vsctl status t3` prints all settings of one strip.
- [x] Tests: each control sends its command; an unknown setting cannot be changed; keyboard and screen reader reach every control. Screenshots at 1000, 1600 and 2560 points.
- [x] Commit.

### Task 3: routing and takes

**Files:** Create `vs-proto/src/routing.rs`, `vs-engine/src/{routing,takes}.rs`, `vs-studio/src/{routing,takes}.rs`; modify `engine.rs`, `command.rs`, `state.rs`, `vsctl`; tests beside them.

**Interfaces:** Produces
- `State::routes: [[Value; 26]; 16]` (bus, strip), `State::takes: [Value; 16]`
- `Command::{Route { bus, strip, on }, Take { track, take }, RestoreRoutes { routes: Box<[[bool; 26]; 16]> }}`
- `routing::{parse(&[u8]) -> Result<Routes, FileError>, write(device, &Routes) -> Vec<u8>}`
- `State::transfer: Option<Transfer { done, of }>`

- [ ] Restore writes one row of 16 or 10, reads it back, and goes on only when it matches; a difference ends it with the bus named.
- [ ] Tests: file round trip against one written by the Atari code through the harness; each malformed file; a restore interrupted by silence, song change, play and a wrong read-back.
- [ ] Window: a 26 by 16 matrix, and a 16 by 16 take grid with pick and apply. Files in `$XDG_DATA_HOME/vs-studio/`, written to a temporary name first and the previous one kept.
- [ ] `vsctl route 3 t5 on`, `vsctl routes save NAME`, `routes restore NAME --yes`, `vsctl take t3 2`.
- [ ] Commit.

### Task 4: effects

**Files:** Create `vs-proto/src/effects.rs`, `vs-engine/src/effects.rs`, `vs-studio/src/effects.rs`; modify as in Task 3.

**Interfaces:** Produces
- `effects::catalogue() -> &'static [Algorithm { name, fields: Vec<Field { address, width, low, high, name }> }]`, all 824 fields
- `State::effects: [Unit; 4]` with `algorithm: Value16`, `name`, `return_level`, and the 114 parameter bytes
- Master insert of each unit: mode 0 or 1, send, return at `02 11 16 + 3 * unit`.
- `Command::{Effect { unit, field, value: i16 }, EffectReturn { unit, value }, Algorithm { unit, number, confirmed }, Patch { unit, number, confirmed }}`

- [ ] A field write names the algorithm it was made for and is refused when the recorder's is another.
- [ ] Tests: signed values of both widths at both limits against the Atari's; unit 2 and 4 refuse the five algorithms; a panel change of the algorithm drops the pending writes; patches 210 to 299 are refused.
- [ ] Window: four units, each with name, return level and its fields grouped by the part before the colon (EQ, Reverb, Delay), as knobs.
- [ ] `vsctl fx 1`, `vsctl fx 1 set "Reverb: Effect Level" 40`, `vsctl fx 1 patch 12 --yes`.
- [ ] Commit.

### Task 5: finish

- [ ] On the real recorder, on whatever song is open: one EQ value, one send level, one insert level, one route and one effects parameter changed and put back, each confirmed by a separate read. Results in `linux/HARDWARE.md`.
- [ ] README, gates of plan 1 Task 6, one fresh review of the branch since plan 1, fixes, commit.
