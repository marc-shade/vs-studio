# VS Studio for Linux: design

Status: approved by Marc on 2026-12-18.

## Intent

Marc's 1040ST is going to a repair shop and the Roland VS-1680 is now connected to ai-lab through a Roland UM-ONE. He wants a native, modern Linux version of VS Studio that runs the recorder, and he wants to keep maintaining the Atari version beside it. Claude and Codex must be able to operate the recorder through it too.

Decided by Marc: Rust; a custom GPU interface with egui; the first release covers everything the Atari version does; both ports are maintained.

## Goals

1. Run the real VS-1680 from Linux with every function the Atari version has (list below).
2. One protocol, two programs: a wire-format or file-format difference between the ports fails a test.
3. Songs, mix snapshots and routing templates open in either port.
4. A command-line tool gives Claude, Codex and scripts the same operations as the window.
5. All 16 tracks and 10 inputs visible at once, with smooth meters.

Non-goals for this release: functions the Atari version lacks (native scenes, marker list, loop and punch points, tempo map, Automix editor, event lists, scrub, mastering, disc and drive operations); audio streaming to the PC; VS recorders other than the VS-1680; a web version.

Anti-goals: any change to Atari behaviour or binary; a Linux window that copies the 640 x 200 layout; a control that shows a value the recorder has not reported or been sent; writes to the recorder that the user did not ask for.

## Constraints

- Hardware facts: UM-ONE on ALSA; recorder displays Device ID 17 (wire 0x10), model 00 0E. On 2026-12-18 it answered the identity request and an RQ1 for 32 bytes at 02 00 00.
- Recorder settings the user makes on its panel: MMC Slave, MIDI Thru Out, SysEx Rx/Tx On, Mixer Control Type C.C.
- MIDI runs at 31,250 baud: about 1 ms for a three-byte message. The Atari spaces mixer and effects DT1 writes 30 ms apart and background reads 120 ms apart; remote-operation commands and on-demand reads are not spaced. The Linux queue applies 30 ms between all DT1 writes and waits for a reply, or the Atari's timeout, between reads. It queues a write the Atari would refuse. Timing is therefore a Linux rule and is not part of conformance.
- The branch starts from `feature/sidecart-control` (eca2970), which contains `main` plus the newest Atari functions. It has to be merged before or with this one.
- Work happens in /data/projects/vs-studio-linux on `feat/linux-app`. Codex's checkouts are not edited. Agents do not push to main; Marc pushes.
- No vendored third-party source. Crates come through Cargo with a committed Cargo.lock.

## Approaches

| Approach | Trade-off | Outcome |
|---|---|---|
| Rust app, Atari C unchanged, shared conformance tests | Two protocol implementations, kept equal by tests | Chosen |
| Compile the Atari C into the Linux app | One implementation, but globals, GEMDOS files, 200 Hz polling and 4,096-event limits come along | Rejected; the C is used as the test reference instead |
| Rewrite both in Rust | One language, but 68000 Rust is experimental and would replace hardware-tested code | Rejected |

Interface toolkit: GTK 4 + libadwaita, egui and Tauri were offered. Marc picked egui: a hardware-console look that also runs on his Macs. Its cost is weaker desktop integration; AccessKit support stays enabled.

## Structure

```
vs-studio/
  *.c *.S *.py            Atari app and virtual recorder, where they are today
  vsfx.json               effects catalogue, read by both ports
  conformance/            shared test data + C harness (new)
  linux/                  Cargo workspace (new)
    crates/vs-proto       bytes <-> typed messages; registers; effects catalogue; file formats. No I/O, no clock.
    crates/vs-engine      recorder state, request queue, sequencer, snapshots, routing, audio edits. Time is passed in.
    crates/vs-link        MIDI ports, named-pipe port for the virtual recorder, engine thread, control socket
    crates/vsctl          command-line tool
    crates/vs-studio      egui application
```

**Data flow.** The MIDI callback only timestamps bytes and puts them on a channel. One engine thread owns all recorder state, sends all MIDI, and publishes an immutable state snapshot. The window and the control socket send commands to that thread and read snapshots. The window never touches MIDI.

**Values.** Every recorder value is Unknown, Reported (from the recorder) or Sent. Sent values are read back once, after the control has been still for 300 ms. The window draws the three differently; unknown shows `--`.

**Port sharing.** The app and `vsctl` must not both own the MIDI port. The app opens a Unix socket at `$XDG_RUNTIME_DIR/vs-studio/control.sock` (directory 0700, socket 0600, JSON lines). `vsctl` uses the socket if the app is running and opens the port itself otherwise. Nothing listens on the network.

**Separate synth ports** (Marc, 2026-12-18). The recorder has its own port. The sequencer has an optional input port for a keyboard and an output port per MIDI channel, chosen in Session and remembered by device name. With none chosen, notes use the recorder's port as on the Atari. Capture takes notes from the keyboard port and mixer moves from the recorder. Only the recorder's port carries MMC, SysEx and clock input. A missing port is shown as missing; its notes are not sent elsewhere. Port choices are kept in the app's settings, so song files stay readable on the Atari.

**MIDI library.** `midir`, which covers ALSA on Linux and CoreMIDI on macOS. The app picks the port by identity reply, remembers it, and reconnects when the USB cable returns. On reconnect everything becomes Unknown and is read again.

## Functions in the first release

| Area | Functions (Atari parity) |
|---|---|
| Transport | Zero, rewind, forward, play, stop, record with confirmation, punch out, MTC/clock position, eight locators store/recall |
| Mixer | 16 tracks and 10 inputs: level, pan, mute, meters in dB, read mix, phase, solo, fader groups. Arm is for tracks only, as on the Atari |
| Strip detail | EQ, sends with Off/Pre/Post, send pan, FX inserts for strips and master |
| Effects | Four units: read, bank/program, algorithm with confirmation, catalogue parameters, return level |
| Routing | 16 buses x 16 tracks and 10 inputs as one matrix; nine templates, capture and verified restore |
| Takes | 16 x 16 V-Track grid, read and apply with read-back |
| Audio | Name, rename, event count, waveform, start/end/to marks, copy, move, insert, cut, erase, swap, undo, redo |
| Arrange/edit | 16-channel sequencer, note editor, copy/paste bar, capture/overdub, loop, internal or MIDI clock |
| Session | Identify, setup read and sync choice, meter transmit, mix capture/recall, song title and count, MIDI song slots |
| Input | Keyboard shortcuts matching the Atari's letters; gamepad with the same four presets (Studio, Mixer, Transport, Locators) and remapping |

**Files.** SMF format 0 at 24 PPQN, `VSMIX.SYX` (54 bytes) and `ROUTE1..9.SYX` stay byte-compatible. The default folder is `$XDG_DATA_HOME/vs-studio`; any folder can be opened, including a mounted Atari disk. Saves write a temporary file, keep the previous one as `.BAK`, then rename. Internal limits are higher than the Atari's; saving a song past 4,096 events or 128 bars warns that the Atari cannot open it. The joystick map is per-port and not shared.

**Screens.** A fixed transport bar with large timecode, song name and link state; pages for Mixer, Arrange, Takes, Audio, Effects, Routing and Session. The mixer shows all 26 strips at 1600 px and scrolls below that; selecting a strip opens its detail panel. Dark theme, scalable 100 to 200 percent. Double-click resets a fader to 0 dB (value 100); Shift-drag is fine adjustment; the wheel trims by one.

```
 |<  <<  >  []  O     00:01:23:14    Song 001        VS-1680 connected
 Mixer | Arrange | Takes | Audio | Effects | Routing | Session
 [1][2][3][4] ... [16]   |   IN [1] ... [10]
  |  |  |  |        |    |       |         |
 Selected strip: EQ   sends   inserts   V-Tracks
```

## Safety on the real recorder

- Connecting only reads, except meter transmit, which changes a recorder setting and stays off until the user enables it.
- Record, mix recall, routing restore, algorithm change, locator store and all audio edits ask first. In `vsctl` they need `--yes`.
- Audio edits, renames and routing transfers are refused while the transport moves. The Atari infers movement from its own commands and MIDI Start/Stop, which misses the recorder's own panel in MTC mode. Linux instead reads the recorder position twice (remote command 04) immediately before such an operation and refuses if it changed or was not answered.
- The timecode display uses MTC when present and otherwise polls the position while the window is visible. The app never changes the recorder's sync generator by itself.
- Agent tests on the real VS-1680 (Marc, 2026-12-18: "Restorable changes on any song"): reads are free. A setting may be changed on whatever song is open only if its value was read first, and the old value is written back and read again to confirm. This covers level, pan, mute, EQ, sends, inserts, routing switches, V-Track choice and effects parameters. An algorithm or patch change counts as restorable only after all of that unit's parameters were read.
- Recording, audio edits, renames and locator stores wait for a scratch song Marc has opened. The test tool takes the song title as an argument, reads the title from the recorder and stops if they differ.

## Verification

1. **Conformance.** `conformance/harness.c` compiles the unchanged Atari C files with stub screen, file and clock functions: engine, sysex, song, routing, takes, audio, effects, console, ui and identity. The last three hold most mixer, insert, effects, setup and song-title logic. All pass a host syntax check; linking them is the first task of step 1. Each script is one operation (for example "pan track 3 to 40" or "restore routing template 2") with the recorder's replies. The Rust engine must send the same messages in the same order and reach the same recorder values and saved files. Startup reads, retries, timing and extra read-backs are excluded, so the Rust design stays free. Decoder scripts also cover bad checksums, truncated packets and running status. Scripts live in `conformance/*.json`.
2. **Virtual recorder.** `virtual_vs.py` gains a mode without Hatari that serves the named pipes. The Linux app runs the full recording workflow against it: route, arm, record, punch out, edit, read back PCM.
3. **Window.** Automated interaction tests click the real widgets with `egui_kittest` and check the MIDI sent. Screenshots are reviewed at 1x and 2x.
4. **Real VS-1680.** Each function is marked read-tested, write-tested or not tested on hardware in `linux/HARDWARE.md`.
5. **Atari regression.** `build_studio.py` and the existing Atari tests still pass, and `VSTUDIO.PRG` is unchanged.

Performance targets, measured on ai-lab: 60 fps with all 26 meters moving, under 5 percent of one core when idle, fader drag to MIDI send within 10 ms.

## Delivery order

1. `vs-proto` and conformance harness.
2. `vs-engine`, `vs-link`, `vsctl`: transport, mixer reads and meters on the real recorder.
3. Window with transport and the 26-strip mixer. First version Marc can use.
4. Strip detail, effects, routing, takes.
5. Audio page and sequencer.
6. Session, gamepad, desktop entry and icon, user guide, release build. Then an `atari` mod update so `/atari vs` can start the Linux app.

Each step ends with its tests passing and a check on the real VS-1680.

## Left to the builder

Crate versions, visual styling inside the layout above, internal types, the exact `vsctl` grammar, icon. Rust is pinned in `rust-toolchain.toml` (1.99.0 is installed on ai-lab).

## Gaps / not covered

- Whether the recorder answers position reads while it plays has not been checked; the moving-transport check depends on it.
- MMC Play, Stop and Record from the UM-ONE have not been tried on the recorder; only reads have.
- The macOS build is expected to work from the same source and is not part of the first release's tests.
- egui's minimum Rust version and behaviour on Marc's GNOME Wayland session are unchecked.
- Packaging is a per-user install with a desktop entry; RPM or Flatpak is undecided.
