# VS Studio for Linux: user guide

This guide is for working with the program. `README.md` is the reference: every
key, every `vsctl` command, the file formats and the known limits.

## 1. Connect

1. Connect a MIDI interface to the VS-1680 in both directions: interface OUT to
   recorder MIDI IN, recorder MIDI OUT to interface IN.
2. On the recorder's MIDI page set SysEx Rx and SysEx Tx to On, and Control
   Change Rx to On.
3. Start "VS Studio" from the application menu, or type `vs-studio`.

VS Studio asks every MIDI interface for a VS-1680 and takes the one that
answers. The Device ID can be any. At the top right a green dot and "VS-1680,
Device ID 17" show the connection. If the recorder does not answer, the window
says what to check, and it connects by itself when the recorder is back.

## 2. Read the window

- The row of buttons at the bottom chooses the page. The keys `1` to `7` do the
  same: MIXER, ROUTING, V-TRACKS, EFFECTS, AUDIO, ARRANGE, SESSION.
- While the recorder plays, the time at the top is dim: the VS-1680 does not
  say where it is then, so the computer counts on from where it started. When
  it stands, the time is the recorder's own again. For the recorder's own time
  while it plays, set its sync generator to MTC (SESSION page).
- The transport is at the top on every page. Keys: `Z` zero, `W` rewind, `F`
  forward, `S` stop, `P` play, `R` record, `O` punch out, Space play or stop.
- `--` means the recorder has not reported that value yet.
- A dim number or an outlined button was sent and is not confirmed yet.
- Whatever changes sound that cannot be put back by one more click asks first:
  recording, loading an effect, an audio edit, a rename, storing a locator,
  recalling a mix, restoring a routing.

## 3. Mix

- Drag a fader or a pan knob. Hold Shift for fine steps. The wheel and the
  arrow keys move one step. A double-click sets 0 dB or centre.
- Click the number at the top of a strip to select it, or use the left and
  right arrow keys. EQ / FX (key `E`) opens the panel of the selected strip:
  phase, fader group, EQ, sends and inserts.
- Click the coloured word on a track to choose play, arm, source or mute.
- METERS asks the recorder to send its meters. It is off when the recorder starts.

## 4. Record

1. Arm the tracks (coloured word on the track, or on the recorder).
2. Press `R` or the record button. The question names the armed tracks, read
   from the recorder at that moment.
3. Answer "Start recording".

The recorder cannot report that it records. The display says "Record sent"
until it stops. Look at the recorder's REC light.

## 5. Routing, V-Tracks, effects, audio

- ROUTING: which strip feeds which of the 16 busses. Save a routing under a
  name and restore it later. A restore keeps the routing from before as
  "Before restore 1", 2 and so on.
- V-TRACKS: which V-Track each track uses. It changes only while the recorder
  stands still.
- EFFECTS: the four effect units. The left and right arrow keys choose the unit.
  Loading another effect or a patch asks first.
- AUDIO: name, pieces and waveform of any V-Track, and the recorder's own
  edits (copy, move, insert, cut, erase, swap, undo, redo). Drag over the
  waveform to mark a part. Turn the wheel to zoom. Hold Shift to scroll.

## 6. Play a song with the synthesizers

The ARRANGE page is a sequencer: 16 channels by bars.

- Play, Stop, Record and Zero start, stop and place the song and the recorder
  together. Shift+Space plays the song without the recorder.
- "Clock: computer" keeps the time in the computer. "Clock: recorder" follows
  the MIDI clock of the recorder. For that, set the recorder's Sync Gen. to
  MIDI clock (SESSION page).
- At the left of each channel choose where it plays: the recorder's port, or a
  port of its own for a synthesizer. The keyboard can have its own port too.
- With Capture on, what you play on the keyboard and move on the mixer while
  the song plays goes into the song.
- Enter opens the notes of a bar. `C` copies a bar, `V` pastes it into an empty
  one, Delete clears it. Ctrl+Z and Ctrl+Y undo and redo. Ctrl+S saves.
- "Mixer moves" decides whether controllers in the song move the recorder's
  mixer. It is off for files of other programs.

Songs are MIDI files that the Atari version opens too, up to 128 bars and 4096
events. A save says when a song is larger than that.

## 7. The recorder itself (SESSION)

- RECORDER and MIDI SETTINGS show what the recorder reports. The page reads
  them when it opens.
- MTC and MIDI clock change the recorder's sync generator, while it stands still.
- "Rename..." writes a new title of up to 12 characters for the song that is open.
- "New song..." shows the steps to press on the recorder, and counts the songs
  before and after.
- "Go to" recalls a locator at once. "Store" writes the place where the
  recorder is into a locator, after a question.
- A mix is the level and pan of the 16 tracks. Give it a name and press "Save
  mix". "Recall mix..." sends one back after a question. It first reads the
  levels and pans from the recorder again and keeps them as "Before recall 1",
  2 and so on. Stay on the page until it says so: when the page is left, or
  the recorder or its song changes before that, nothing is recalled.

The line at the top of the page tells how a change ended, for example "Sync
generator MTC: confirmed by the recorder." A change that another program sent,
such as `vsctl`, is told with "sent from elsewhere".

## 8. Gamepad

A gamepad works as the joystick of the Atari version. The left stick or the
hat gives up, down, left and right. The first two buttons are Fire: A and B
on a pad that has those. One direction
counts at a time: let go of one before you press the next.

Without a saved map, on the MIXER page left and right choose the strip, and up
and down move its fader one step. On the EFFECTS and AUDIO pages left and
right choose the unit or the track. On the other pages the directions do
nothing. Fire plays, or stops while the recorder or the song goes.

A map file from the Atari disk works here: copy `JOYMAP.CFG` to
`~/.config/vs-studio/`.

To change that, open the SESSION page:

1. Choose a preset (Studio, Mixer, Transport, Locators), or
2. choose an input (click it, or press it on the gamepad), then choose its
   action from the list.
3. Press "Save map".

Record from the gamepad asks first, as the `R` key does. The gamepad counts only
while the VS Studio window has the focus. A game played with the same gamepad
moves nothing on the recorder.

## 9. Akai MIDImix

The faders of an Akai MIDImix move the faders of the recorder.

1. Plug it in with USB.
2. Open the SESSION page and choose its port in the group AKAI MIDIMIX. The
   choice is kept.
3. Press SEND ALL on the MIDImix. The window now knows where its controls stand.

| On the MIDImix | On the recorder |
|---|---|
| Fader | level of the track |
| Top, middle, bottom knob | send to FX1, send to FX2, pan |
| MUTE, REC ARM | mute and arm, as `M` and ARM in the window. Not while the recorder records |
| BANK LEFT, BANK RIGHT | tracks 1 to 8, tracks 9 to 16 |
| MASTER, SOLO | nothing |

A pink line on the MIXER page marks the eight tracks that it works now.

A fader moves nothing until it passes the recorder's value, so that a level
never jumps. Until then a pink outline shows where your fader stands. The arrow
in it shows which way to move. Knobs do the same with a pink arrow.

While the recorder records, this program reads nothing from it. If you move a
fader on the recorder itself then, do not use the same one on the MIDImix until
the recording ends: its level could jump.

A send knob changes the send level. The send itself is switched on in the
EQ / FX panel.

The lamps show what the recorder has: MUTE is lit for a muted track and REC ARM
for an armed one. Record is asked about in the window. With Capture on, what
you move while the song plays goes into the song.

## 10. Files

| What | Where | Atari file |
|---|---|---|
| Songs | `~/.local/share/vs-studio/songs` | MIDI files of the Atari's sequencer |
| Routings | `~/.local/share/vs-studio/routing` | `ROUTE1.SYX` |
| Mixes | `~/.local/share/vs-studio/mixes` | `VSMIX.SYX` |
| Gamepad map | `~/.config/vs-studio/joymap.cfg` | `JOYMAP.CFG` |
| Ports of the channels, the keyboard and the MIDImix | `~/.config/vs-studio/settings.json` | none |

Each save keeps the file from before with the ending `.bak`.

## 11. From a terminal

`vsctl` does most things without the window, and uses the window's connection
when it is open. Examples: `vsctl status`, `vsctl set t3 level 100`,
`vsctl mix save rough`, `vsctl recorder`. The full list is in `README.md`.

## Gaps / not covered

- This guide was written from the program's tests and its README. Nobody has
  worked through it step by step at the recorder.
- `HARDWARE.md` lists what was tried on a real VS-1680. Ports of their own for
  synthesizers, the audio edits, recording and the window with a real gamepad
  were not.
- The guide does not cover `vsctl` in full, the control socket or running
  without a recorder: see `README.md`.
