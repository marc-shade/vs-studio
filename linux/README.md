# VS Studio for Linux

Controls a Roland VS-1680 recorder over MIDI: transport, 16 tracks and 10 inputs
with level, pan, mute, solo, arming and meters, and EQ, sends and effect inserts
of every strip, V-Tracks, bus routing and the four effect units. It is the Linux port of the Atari
program in the folder above, and follows its MIDI behaviour message by message.

![Mixer page while the recorder plays: 16 tracks and 10 inputs with faders and meters, and EQ, inserts and sends of track 1](screenshots/mixer.png)

| | |
|---|---|
| ![Arrange page: the song's 16 channels by bars, and the notes of one channel](screenshots/arrange.png) | ![Audio page: the waveform of a V-Track with a part marked for an edit](screenshots/audio.png) |
| ARRANGE: the sequencer's song and the notes of a bar | AUDIO: the waveform of a V-Track, with a part marked |
| ![Session page: the recorder's settings, song, locators, mixes and gamepad](screenshots/session.png) | |
| SESSION: the recorder's settings, song, locators and mixes, and the gamepad | |

The pictures show the program with the [model of the recorder](#without-a-recorder)
and a made-up song.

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
| ARRANGE, key `6` | the sequencer's song: 16 channels by bars, each cell with its number of notes. Arrow keys, Home and End move; Enter opens the bar's notes; `C` copies the bar and `V` pastes it into an empty one; Delete clears it; `L` moves the song there; Ctrl+Z and Ctrl+Y undo and redo; Ctrl+S saves; Shift+Space plays the song without the recorder |
| SESSION, key `7` | the recorder itself: model and Device ID, its seven MIDI settings, the title of its song and how many songs its disk has, its 8 locators, and mixes (levels and pans of the 16 tracks) saved under names. The page reads settings and song when it opens. Changing the sync generator, renaming the song, storing a locator and recalling a mix each ask first; the first three and the mix are read back from the recorder, and the line on top tells the result. A recall saves the mix from before as "Before recall 1", 2 and so on. New song... shows the steps on the recorder and the number of songs before and now |
| Gamepad | the Atari's joystick. The left stick or the hat is up, down, left and right; the first two buttons are Fire (A and B on a pad that has those). The SESSION page says what each of the five does: one of the Atari's four presets, or any of its 24 actions for each input. Save writes the Atari's file format to `~/.config/vs-studio/joymap.cfg` and keeps the file from before as `joymap.bak`; a `JOYMAP.CFG` copied there from the Atari's disk is read, and replaced at the next save. Without a saved map: on the mixer left and right choose the strip and up and down move its fader one step, the strip first when both come together; on EFFECTS and AUDIO left and right choose the unit or the track; on the other pages the directions do nothing, as on the Atari; Fire plays, or stops while the recorder or the song goes. A stick counts from half of its way until it is back at a quarter. Record asks as the `R` key does. On the SESSION page a press only chooses its input. The gamepad counts only while this window has the focus, so that a game played with it moves nothing here; while a text field or a question has the keyboard, it does nothing either |
| Akai MIDImix | a USB mixer whose faders move the recorder's. Choose its port once on the SESSION page. The eight columns are tracks 1 to 8, or 9 to 16 after BANK RIGHT: fader level, knobs from the top FX1 send level, FX2 send level and pan, MUTE and REC ARM as the window's M and ARM. These two do nothing to a track's status while the recorder records. The lamps show what the recorder has. A fader or knob moves nothing until it passes the recorder's value, which is read again first if it was not heard in the last quarter of a second; until then a pink outline on the mixer page shows where it stands and which way to go. A pink line marks the eight tracks it works now. SEND ALL tells the window where all controls stand. Recording is asked about in the window only. MASTER and SOLO do nothing |
| Notes of a bar | arrows move by the grid, Page Up and Down by a bar, Shift with up or down by an octave; Enter puts a note or takes the one there away; with a note selected, `+` and `-` change its velocity, `[` and `]` its length, Delete removes it; Esc goes back to the bars |
| METERS | asks the recorder to send its meters; it is off when the recorder starts |

Restoring a routing checks each row of switches on the recorder before it sends
the next one, and saves the routing from before as "Before restore 1", 2 and so on. The
files are in `~/.local/share/vs-studio/routing`, in the format of the Atari's
`ROUTE1.SYX`.

A mix is the level and pan of the 16 tracks. `vsctl mix save NAME` reads both
rows and keeps them in `~/.local/share/vs-studio/mixes`, in the format of the
Atari's `VSMIX.SYX`; `vsctl mix restore NAME --yes` sends them, reads both rows
back, and saves the mix from before as "Before recall 1", 2 and so on. A mix
saved from a recorder with another Device ID is not used. Before a recall, in
the window and in `vsctl`, both rows are read from the recorder again, and the
mix from before is kept only as the recorder reported it: when one of the 32
values did not come, nothing is recalled. In the window the recall is given up
when the recorder or its song changes, or the page is left, before that read
is done. A result of a change that another program sent is shown there with
"sent from elsewhere".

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

The real VS-1680 gives its position only while it stands or winds. While it
plays it answers the question with "busy", and that answer is how the program
knows that it plays. The time then runs on in the computer, from the last
position the recorder gave: it is shown dim, `vsctl` prints "about" before it,
and in JSON `position_counted` is true. The recorder's own position is back
when it stands. With the recorder's sync generator on MTC the time is the
recorder's own all the while.

## Song and synthesizers

The song plays with the recorder: Play, Stop, Record and Zero in VS Studio
start, stop and place both. "Clock: computer" keeps the time here, and Play
pressed on the recorder itself starts only the recorder. "Clock: recorder"
follows the MIDI clock the recorder sends, and the song waits for it. With
Capture on, what is played on the keyboard and moved on the mixer while the
song plays goes into the song. When the song stops, every note that still
sounds is ended and the sustain pedal is lifted.

Each channel plays on the recorder's port or on a port of its own, chosen at
the left of its row; the keyboard can have its own port too. The choice is kept
in `~/.config/vs-studio/settings.json`. A port given as a path has to be a MIDI
device or a named pipe. Messages that load a sound on a synthesizer (program
change, bank select) never go to the recorder, where they would load a scene or
an effect.

Controllers that the recorder takes as mixer moves are sent to it only while
"Mixer moves" is on. It is off for files of other programs. A save writes the
choice into a file `NAME.moves` beside the song, because the Atari version
cannot open a song with anything but notes, controllers and tempo in it. That
file names the exact song file it is about. A song file that was changed or
put back by hand, or by another program, opens with "Mixer moves" off. A song
with no such file, such as one from the Atari's disk, opens with it on when VS
Studio wrote it. The choice is part of the song: changing it makes the song
unsaved. A bar copied from a song with "Mixer moves" off is pasted into a song
with it on without the controllers that would move the mixer, and the window
says so.

Note timing, measured on this computer through pipes at 137 BPM: 95 of 100
notes start within 0.7 ms of one another, and the first note of a run came
2.2 ms late.

Songs are MIDI files in `~/.local/share/vs-studio/songs`, 24 ticks a quarter
note, as the Atari version writes and reads them. Saving keeps the file from
before as `NAME.bak`, and says so when a song has more than the 128 bars or
4096 events the Atari version can open. Saving under the name of another song
asks first in the window and needs `--yes` in `vsctl song save`; the file of
the song that is open is saved again without a question. Files of other
programs open with their notes moved to the nearest tick; the window says how
many moved, and when a file holds more tracks than its header counts.

## Command line

`vsctl` uses the window's connection when it is open, and its own otherwise. It
ends with code 0 only when the recorder confirmed the change, with 3 for a record
command, locator recall or effect patch, which the recorder cannot confirm, and otherwise with 1.

    vsctl status                 vsctl set t3 level 100
    vsctl --json status          vsctl set i1 pan 64
    vsctl watch                  vsctl arm t3
    vsctl transport play         vsctl transport record --yes
    vsctl recall 2               vsctl store 2 --yes
    vsctl meters on              vsctl read
    vsctl status t3              vsctl set t3 low-gain 70
    vsctl set i2 fx1-switch post vsctl set t3 insert1-send -6
    vsctl set t5 bus3 on         vsctl set t3 take 2
    vsctl routes save live       vsctl routes restore live --yes
    vsctl mix save rough         vsctl mix restore rough --yes
    vsctl recorder               vsctl recorder rename "Scratch 2" --yes
    vsctl sync mtc --yes         vsctl sync clock --yes
    vsctl fx 1                   vsctl fx 1 set "Reverb: Effect Level" 40
    vsctl effects                vsctl fx 1 algorithm 14 --yes
    vsctl fx 1 return 90         vsctl fx 1 patch 12 --yes
    vsctl audio show t1v1        vsctl audio wave t1v1 0 1:30
    vsctl audio undo --yes       vsctl audio copy t1v1 0 12.5 t2v1 1:00 --yes
    vsctl song                   vsctl song open "First take" --yes
    vsctl song tempo 137         vsctl song add 2 3.1 C4 12 90
    vsctl song notes 2 3         vsctl song remove 2 3.1 C4
    vsctl song play              vsctl song port 2 "D-20 MIDI 1"
    vsctl song save              vsctl song keyboard recorder
    vsctl surface "MIDI Mix MIDI 1"    vsctl surface none

The `song` commands need the window to be open: it keeps the song. Places are
bar, beat and tick, `3`, `3.2` or `3.2.12`; a note's length is in ticks, 24 to
a beat. `song play` plays without the recorder, `transport play` plays both.
`surface` needs the window too. Without a port it tells which tracks the
MIDImix works and which of its controls have not taken over yet.

Other programs can talk to `$XDG_RUNTIME_DIR/vs-studio/control.sock`, one JSON
object a line: `{"ask":"state"}`, `{"ask":"watch"}` or a command such as
`{"cmd":"set","strip":"t3","param":"level","value":100}`. A command is answered with
its number; states whose `commands` is at least that number include it. Only your
user can open the socket.

`vsctl status` waits up to 15 seconds for the recorder to answer and ends with
code 1 when it does not. `vsctl status --now` prints at once what is known, and
which state the connection is in (`link` in the JSON: `lost`, `connecting`,
`online` or `silent`): of use while the window is open, which has asked the
recorder already. The `atari` mod's `/atari vs linux` reads the window so.

With `--json`, the output is the state alone, or the list that was asked for
(`song list`, `song notes`). What a command says besides, such as the note it
added or that a song is too long for the Atari, goes to the error output.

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

Two rules have to hold in every case, so they are proved and not only tested:
a mixer's fader never makes a level jump, and recording is sent only for tracks
that the user agreed to. They are in `proofs/Spec.lean`, and `proofgate check`
proves them, compares their model with the engine (`tests/model.rs`) and tries
wrong changes that it has to refuse. `proofgate hook` makes every push of a clone
do that. A change that is refused is wrong: do not change a rule to pass.

## Gaps / not covered

Nothing of the Atari version is known to be missing here. `vsctl` cannot copy, paste
or clear a bar of the song. The gamepad was tried with a virtual one through
the kernel's joystick device, and its reader with a real one: see
`HARDWARE.md`. Of mixers with faders, only the Akai MIDImix with the numbers it
is delivered with is known here: there is no table for other ones. It is read from `/dev/input/js0` to `js7`, which Linux has and
macOS has not.
`HARDWARE.md` lists what has been tried on a real VS-1680: the
sequencer, the synthesizer ports and the audio edits have run only against the
model of the recorder and against pipes. The macOS build has not been tried.

The proofs say what the engine sends, not what the recorder does with it. Of
the commands, `tests/model.rs` tries one of each kind, not every value.

Known limits:

- While the recorder records, nothing is read from it. A fader of the MIDImix
  then passes the value that was heard last. If somebody moved the recorder's
  own fader meanwhile and the recorder did not send that as a control change,
  the level can jump.
- The time that is counted while the recorder plays is wrong after a locator
  was pressed on the recorder itself, until it stops. After one that was
  recalled from here, no time is shown until then.
- A position that the computer counts is as good as the two clocks and as the
  moment the recorder really started: on the VS-1680 here it was within 0.07 s
  after 4 and after 16 seconds. It is wrong if the recorder plays at another
  speed (Vari Pitch). The "Set" buttons of the AUDIO page do not take it.
  Whether the recorder also answers "busy" while it records was not tried.
- Play that was pressed on the recorder is seen up to 0.3 s later, and the
  counted time starts that late.
- Two ports with the same name are told apart by a number, which changes when
  one of them is unplugged.
- What a channel plays in the moment it gets another port, before it was sent,
  reaches neither port.
- The recorder's waveform answers do not say which question they belong to. An
  answer that comes after its question was given up is told from the next one
  only by their order.
- Stopping in the same tick as a key was struck leaves a note of no length in
  the song, as on the Atari. A song saved in that tick has the note with no
  length too: a key that is held has its release at the place that plays.
- Two notes of one key on one channel that start on the same tick (from
  `vsctl song add` or a file) read as one note of no length and one that ends
  at the first release. Taking both out leaves the later release in the bar,
  because a note is taken out up to the next strike of its key, as on the
  Atari, and the bar no longer counts as empty.
- With "Clock: computer", Play pressed on the recorder itself starts only the
  recorder, as on the Atari. Play here starts both.
- A keyboard given as a path is read once a millisecond.
- Of a gamepad, only the left stick, the first hat and the first two buttons
  are used, and which buttons those are is the gamepad's choice. Two gamepads:
  the one with the lower number is read. A device without a button of a
  joystick or gamepad is not read, because some keyboards and mice come as
  joysticks, and neither is one that also has letter keys or a mouse button.
  Axes renamed with `jscal` are not known here: the stick and the hat are
  taken where the kernel's own list has them.
- The MIDImix has no motors. After another song, another bank, or a change
  made in the window or at the recorder, a control has to pass the new value
  before it moves it again.
- When VS Studio is killed instead of closed, the lamps of the MIDImix stay as
  they were until it starts again.
- A MIDImix whose numbers were changed with Akai's editor does other things
  than its labels say, or nothing.
- One direction of the gamepad counts at a time. Up or down that comes while
  left or right is held, or the other way round, counts for nothing until it
  is let go, because a real d-pad gave "up" by itself while "left" was
  pressed. The Atari takes both directions of a joystick held at an angle.
- On the V-TRACKS page the gamepad's directions do nothing. The Atari moves
  its marker there, and this page has none: a click chooses at once.
- On the SESSION page a press on the gamepad only chooses its input, also
  when that input is Stop. The Atari has a page of its own for the map.
- A recall of a mix in the window takes as long as the read of the mixer
  before it. A second yes during that read takes the place of the first
  recall without a word. `vsctl mix restore` reads and sends within some
  milliseconds: a recorder exchanged in between gets the mix. "Sent from
  elsewhere" is also said of a change that an earlier run of the window sent.
- A take that changes nothing is no step to undo, but it empties what could be
  done again, and Undo pressed in the middle of such a take still makes one
  empty step.
- A key held on the keyboard while its channel is given to another
  synthesizer is released on the old one at once. If the song then plays the
  same key on the new one, letting the key go ends that note early.
- With "Clock: recorder", a song waits as long as the recorder plays without
  sending a clock; set its Sync Gen. to MIDI clock.
- Only one file from before is kept. After a second save, the song that a
  save replaced with a yes is gone.
- Of two song files whose names differ only in the case of the ending
  (`Take.MID`, `Take.Mid`), the list shows one and the one with capitals opens.
- The recorder closes every answer about audio with the same message that
  confirms an edit. VS Studio counts the closings it is owed and holds an edit
  back while one is out. A closing of an answer kind it has not seen closed
  before is waited for 500 ms; one that comes later than that, in the moment
  after an edit left, would be taken for the edit's confirmation.
- An answer to an edit that comes sooner than a MIDI cable can carry the edit
  (0.32 ms a byte) is not believed. A software recorder on a faster link has
  to wait that long, as the model in `conformance/recorder_pipe.py` does.
- `vsctl audio wave` leaves out the last part of a span that ends within one
  step of the highest place the recorder has, about 27 hours in.
- An edit goes out only after the recorder showed its song once and the same
  position twice. That it asks for the song again first is not covered by a
  test of its own: with today's timeouts the order of the questions gives the
  same result.
