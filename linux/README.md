# VS Studio for Linux

Controls a Roland VS-1680 recorder over MIDI: transport, 16 tracks and 10 inputs
with level, pan, mute, solo, arming and meters, and EQ, sends and effect inserts
of every strip, V-Tracks, bus routing and the four effect units. It is the Linux port of the Atari
program in the folder above, and follows its MIDI behaviour message by message.

## Install

Needs Rust (the version in `rust-toolchain.toml`) and, on Fedora,
`alsa-lib-devel libxkbcommon-devel wayland-devel`.

    ./install.sh              # for your user; --uninstall removes it

Connect a MIDI interface in both directions. On the recorder's MIDI page set
SysEx Rx and SysEx Tx to On, and Control Change Rx to On. VS Studio asks every
interface for a VS-1680 and takes the one that answers, whatever its Device ID.

## Window

| Control | Use |
|---|---|
| Fader, pan | drag; Shift for fine; wheel or arrow keys for single steps; double-click for 0 dB or centre |
| Number at the top of a strip, left and right arrow | select the strip for the panel below |
| EQ / FX, key `E` | open or close that panel: phase, fader group, EQ, sends, inserts |
| Coloured word on a track | click to choose play, arm, source or mute |
| Keys | `Z` zero, `W` rewind, `F` forward, `S` stop, `P` play, `R` record, `O` punch out, Space play or stop |
| ROUTING, key `2` | which strip feeds which of the 16 busses; save it under a name and restore it |
| V-TRACKS, key `3` | which V-Track each track uses; changes only while the recorder stands still |
| EFFECTS, key `4` | the four effect units: every field, return level and master insert; loads another effect or a patch after a question. Left and right arrow choose the unit |
| AUDIO, key `5` | name, number of pieces and waveform of any V-Track, and the recorder's own edits: copy, move, insert, cut, erase, swap, undo and redo, each after a question. Drag over the waveform to mark a part, turn the wheel to zoom, hold Shift to scroll |
| METERS | asks the recorder to send its meters; it is off when the recorder starts |

Restoring a routing checks each row of switches on the recorder before it sends
the next one, and saves the routing from before as "Before restore 1", 2 and so on. The
files are in `~/.local/share/vs-studio/routing`, in the format of the Atari's
`ROUTE1.SYX`.

Recording always asks first, and reads from the recorder which tracks are armed
while it asks. The recorder has no way to report that it records, so the display
says "Record sent" until it stops; "Recording" appears when REC was pressed on
the recorder itself. Check its REC light.

`--` means the recorder has not reported a value. A dim number or an outlined
button was sent and is not confirmed yet. Values changed on the recorder itself
show up within about ten seconds, or at once if it sends control changes. EQ
shows the recorder's own numbers from 0 to 127: its manual does not say which
number stands for which frequency. Strips linked as a stereo pair have one EQ
and one set of sends; the panel shows those of the pair. The middle band is
there only while the recorder's EQ Mode is 3-band. The effects' fields are the
recorder's numbers too. While it records, only its position is read.

## Command line

`vsctl` uses the window's connection when it is open, and its own otherwise. It
ends with code 0 only when the recorder confirmed the change, with 3 for a record
command, locator recall or effect patch, which the recorder cannot confirm, and otherwise with 1.

    vsctl status                 vsctl set t3 level 100
    vsctl --json status          vsctl set i1 pan 64
    vsctl watch                  vsctl arm t3
    vsctl transport play         vsctl transport record --yes
    vsctl recall 2               vsctl meters on
    vsctl status t3              vsctl set t3 low-gain 70
    vsctl set i2 fx1-switch post vsctl set t3 insert1-send -6
    vsctl set t5 bus3 on         vsctl set t3 take 2
    vsctl routes save live       vsctl routes restore live --yes
    vsctl fx 1                   vsctl fx 1 set "Reverb: Effect Level" 40
    vsctl effects                vsctl fx 1 algorithm 14 --yes
    vsctl fx 1 return 90         vsctl fx 1 patch 12 --yes
    vsctl audio show t1v1        vsctl audio wave t1v1 0 1:30
    vsctl audio undo --yes       vsctl audio copy t1v1 0 12.5 t2v1 1:00 --yes

Other programs can talk to `$XDG_RUNTIME_DIR/vs-studio/control.sock`, one JSON
object a line: `{"ask":"state"}`, `{"ask":"watch"}` or a command such as
`{"cmd":"set","strip":"t3","param":"level","value":100}`. A command is answered with
its number; states whose `commands` is at least that number include it. Only your
user can open the socket.

## Without a recorder

    ../conformance/recorder_pipe.py --rx /tmp/vs-rx --tx /tmp/vs-tx &
    vs-studio --pipes /tmp/vs-tx /tmp/vs-rx

## Code

| Crate | Holds |
|---|---|
| `vs-proto` | messages and registers; no I/O |
| `vs-engine` | what is known about the recorder, and what to send when; no I/O, no clock |
| `vs-link` | MIDI port, control socket, the thread that runs the engine |
| `vsctl`, `vs-studio` | command line and window |

`../conformance/build.py` runs the Atari sources and writes down what they send;
`cargo test` compares this port with that. Run both after changing either port.

## Gaps / not covered

Not there yet, and in the Atari version: audio edits, the sequencer, locator names
and storing from the window, song files, gamepad. `HARDWARE.md` lists what has
been tried on a real VS-1680. The macOS build has not been tried.
