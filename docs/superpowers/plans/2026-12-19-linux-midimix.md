# VS Studio for Linux, plan 5: the Akai MIDImix moves the recorder's mixer

**Goal:** the 8 faders, 24 knobs and the MUTE, REC ARM and BANK buttons of a USB mixer (Akai MIDImix) work the recorder's tracks, without jumps in a mix.

**Approved by Marc, 2026-12-19, in menus:** faders are track levels, knobs FX1 send level, FX2 send level and pan; BANK chooses tracks 1 to 8 or 9 to 16; a control takes over only when it passes the recorder's value, and the window shows which way to move it; MUTE and REC ARM do what the window's buttons do; arming records nothing, a recording still asks in the window; MASTER, SOLO and SEND ALL change nothing on the recorder; moves are captured into a song when Capture is on; the port is chosen once and kept; `vsctl` can choose and show it.

## What was measured on the real one (USB 09e8:0031, "MIDI Mix MIDI 1")

All on MIDI channel 1. Values 0 to 127, steps of up to 3 in a quick move.

| Control | Message |
|---|---|
| Column n = 1 to 4: FX1, FX2, pan knob, fader | CC 16 + 4(n-1), and the next three |
| Column n = 5 to 8 | CC 46 + 4(n-5), and the next three |
| MASTER | CC 62 |
| MUTE n, REC ARM n | note 1 + 3(n-1), note 3 + 3(n-1), on with velocity 127, off with velocity 127 |
| BANK LEFT, BANK RIGHT, SOLO | notes 25, 26, 27 |
| SEND ALL | all 33 values once |
| Lamps | note on to the same numbers: velocity 1 to 127 lights, 0 puts out. They stay lit when the port is closed |

Columns 2 to 7 were seen only in the SEND ALL order, MUTE 2 singly.

## Approaches

1. **In the engine (chosen).** The worker hands over bytes as it does for the keyboard; the engine knows every value, so pick-up, refusals, capture and lamps are decided in one place and tested without MIDI.
2. In the window, as the gamepad: would stop with the window's focus rules and need its own MIDI thread.
3. A learnable map for any controller: more than was asked for. The table above is one constant, so another layout can follow.

## Decisions

- `vs-engine/src/surface.rs`: `Surface { open, bank, at: [[Option<u8>; 4]; 8] }` in `State::surface`; the private `Hands` hold the parser, what each control holds, and which lamps are lit.
- A control **holds** its value while the recorder's value is the one it set, or for 500 ms after it moved (an echo of an older value must not shake it off). Otherwise it takes over when its way from the last position to the new one touches the recorder's value. Without a last position, only when both are equal. Another bank, another song or recorder, and a port opened again let go of everything.
- A send of a linked pair goes to the strip that has it, as in the window. Pan 0 is sent as 1, the recorder's lowest.
- An unknown value, or no recorder: nothing is sent. BANK works always.
- Mute logic moves from the mixer page to `StripState`, for both.
- Lamps: MUTE lit when muted in either place, REC ARM when armed, BANK the one in use. All out when the port is closed.
- `Command::Surface { port }`; `Ports::surface`; kept in `settings.json`. The port is not asked for a recorder unless `--port` names it. A pipe in its place has no lamps.
- Window: SESSION page, group for the port; on the mixer a line over the 8 tracks in use, and an outlined cap or a dot with an arrow where a waiting control stands.
- `vsctl surface [PORT|none]`, needs the window, as `song`.

## Review focus

1. A waiting fader moves nothing, from either side, also after a bank change and back. (1)
2. The recorder's level changes by hand, in the window or with another song while a fader held it: it waits again. (1)
3. The mixer unplugged and plugged in, or only the mixer plugged in. (2)
4. REC ARM never starts a recording. (1)
5. Lamps follow what the recorder says, not what was pressed. (1, 4)

## Tasks

- [ ] **1. Engine:** `surface.rs`, `StripState::mute`/`arm`, command, state; tests `vs-engine/tests/surface.rs`.
- [ ] **2. Port:** `vs-link/src/surface.rs`, settings, worker, search for the recorder; unit tests and one through a pipe.
- [ ] **3. Window and `vsctl`:** SESSION group, marks, bank line; `vsctl surface`; tests.
- [ ] **4. Real mixer and recorder:** lamps by camera; levels that are moved go back to what they were. README, GUIDE, HARDWARE.
