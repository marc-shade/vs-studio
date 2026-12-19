# Checks on the real VS-1680

Recorder: Device ID 17, software version bytes `00 00 02 02`, on a Roland UM-ONE.

## 2026-12-18, song "Tobias01", transport stopped

| Check | Result |
|---|---|
| `vsctl ports` | `UM-ONE MIDI 1` |
| `vsctl status` | song, position and all values of 26 strips, 0.33 s from start to exit without the position |
| `vsctl set t16 pan 126` | confirmed, exit 0; a separate `amidi` read returned 126 (`7E`) |
| `vsctl set t16 pan 127` | confirmed, exit 0; every strip value equal to the first reading |
| `vsctl set i1 pan 0` | refused, exit 1, nothing sent |
| `vsctl transport record` without `--yes` | refused, exit 1, nothing sent |

## 2026-12-18, the window, same song, transport stopped

The release build ran on a hidden screen; `vsctl` used its socket.

| Check | Result |
|---|---|
| Window finds the recorder by itself | yes, all 26 strips equal to the reading over `vsctl` alone |
| `vsctl meters on`, then `off`, through the window | both confirmed, exit 0; strip values unchanged afterwards |
| Meter messages | 16 strips reported once, then nothing while the song was silent; switched on a second time, 3 s brought no message at all. The recorder seems to send a meter only when it changes |

## 2026-12-18, after the second review (b25d6f2), same song, transport stopped

The window ran on a hidden screen for about 40 seconds; `vsctl` used its socket.

| Check | Result |
|---|---|
| `vsctl set t16 pan 126`, then `127` | both confirmed, exit 0; all strip values equal to the first reading |
| `vsctl --json watch` for 25 s | one line, the first: no value, link state or notice changed while everything was read again |
| CPU with the window idle | 0.5% of one core |

Reads that span several groups of registers, sent with `amidi`, nothing written:

| Asked | Answered |
|---|---|
| 26, 58, 122 and 250 bytes from `02 01 20` (EQ) | one message each, with the registers between the groups as 0 |
| 378 bytes from `02 03 20` (inserts) | 256 + 122 bytes |
| 474 bytes from `02 0B 20` (sends) | 256 + 218 bytes |
| 128 bytes from `04 00 00` (effect 1) | one message |

## 2026-12-18, routing, V-Tracks and effects, read only

`vsctl` a0fb93c and `amidi`, same song, transport stopped, nothing written.

| Check | Result |
|---|---|
| `vsctl status t1`, `routes save`, `--json status` | exit 0; all V-Tracks on 1; t1 to bus 1, t2 to bus 2, i1 to i8 to busses 1 to 8, i9 and i10 to busses 1 and 2 |
| Registers beside the routing of the inputs, `02 09 2A` to `2F` and so on | answered; six columns after input 10 hold switches too, which the manual does not name |
| 108 bytes from `04 00 00`, `04 01 00`, `04 02 00` and `04 03 00` | one message each: Reverb, Delay, Reverb, Delay; unused fields are 0 |
| Return levels, 67 bytes from `02 10 3F` | one message; 100 for all four units; the registers between them are not all 0 |
| Master inserts, 12 bytes from `02 11 16` | one message; all off, send and return at 7 (0 dB) |

## 2026-12-18, changes put back, same song, transport stopped

Each value was moved by one step with `vsctl`, read with a separate `amidi`
request or a new `vsctl`, put back, and read again. Afterwards all strips and
effect units were equal to the first reading.

| Check | Result |
|---|---|
| Track 15 low gain, input 3 FX4 send level, track 16 insert 4 send, track 16 to bus 16 | all confirmed |
| FX4 low EQ gain 0 to -1, return level, master insert send | all confirmed; -1 is `7F 7F` |
| Controllers 12 to 28 on tracks, 71 to 87 on inputs | work on tracks 1 to 9, 11, 13, 15 and inputs 1 to 9; no effect on tracks 10, 12, 14, 16 and input 10 |
| Channel Link, `02 0F 60` on | on for tracks 9 to 16 and inputs 9 and 10. The manual says that a linked pair takes controllers on its odd channel |
| The same settings as data, to the registers of an even strip | stored there, although the pair uses those of the odd strip. The port refuses this |
| Level and pan controllers | work on all 26 strips, linked or not |
| Middle EQ band, as controllers and as data | no effect: EQ Mode, `02 11 36`, is 0 for 2 bands |

The Atari version sends EQ and send changes of an even linked strip and of the
middle band all the same, and shows the value that the recorder ignored.

Waveforms of the same song, whose only recorded tracks are 1 and 2:

| What | Result |
|---|---|
| Amplitude profile, command `0A` | answered at every resolution from 1 to 128 blocks, then `40`. About 4000 blocks a second, so 8192 blocks take 2.1 s |
| One request for 8 million blocks | 15 minutes without any other answer, and the Abort command did not end it. The port asks for 2048 blocks at a time |
| The points | 0 on both tracks from end to end. The raw audio, command `0B`, peaks at 20 of 32768 in the two places read, about -64 dB. Whether the profile is right for louder audio is not known |
| V-Track name, command `0C`, and event count, `10` | answered at once |

## 2026-12-18, after the review of the audio page and the sequencer (a2b146b), same song, transport stopped

Asked with `amidi`, nothing written:

| Asked | Answered |
|---|---|
| Position, command `04` | `42` with the position, then `40` |
| V-Track name, `0C`, of track 1 | `45` with "V.T 1- 1", then `40` |
| Event count, `10`, of track 1 | `48` with first 17, last 24, count 4, then `40` |

The real recorder closes each of these answers with `40`. The model of the
recorder (`virtual_audio.py`) closes only waveforms, so the engine learns for
each kind of answer whether it is closed.

With `vsctl` alone, then with the release build's window on a hidden screen
for 51 seconds and `vsctl` on its socket:

| Check | Result |
|---|---|
| `vsctl status`, `status t1` | song, position and strips, exit 0 |
| `vsctl audio show t1v1`, `t2v1` | "V.T 1- 1" and "V.T 2- 1", 4 pieces each, exit 0 |
| `vsctl audio wave t1v1 0 2 --points 8`, `0 4 --points 32`, `t2v1 0 30 --points 64` | all points read, all 0, exit 0. The 30 seconds were read in parts of 2048 blocks |
| `vsctl set t1 level 56`, then `55` | both confirmed, exit 0; `status t1` showed 56, then 55 again |
| `vsctl song`, `tempo`, `bars`, `add`, `notes`, `save`, `new`, `open`, `remove`, `undo`, `locate`, `keyboard` through the window | each exit 0, with songs in a scratch folder. Nothing of this goes to the recorder while the song does not play |
| `vsctl song` without the window | refused, exit 1, no MIDI port opened |
| `vsctl --json watch` for 15 s | one line: nothing changed |
| CPU of the window | 2.9% of one core over the 51 seconds, start and waveforms included |

## 2026-12-18, gamepad, without the recorder

No gamepad was at hand. A virtual one ("VS Studio test pad": two sticks, two
triggers, a hat, two buttons) was made with the kernel's `uinput` and read
through `/dev/input/js0`, as a real one is, by
`cargo test -p vs-studio --lib -- --ignored a_real_gamepad --nocapture`.

| Check | Result |
|---|---|
| Plugged in 2 seconds after the reader started | found, named "VS Studio test pad"; from the kernel's list of axes `3003f`: stick on axes 0 and 1, hat on axes 6 and 7 |
| What the kernel says about it | keys `3000000000000 0 0 0 0`, which has buttons of a gamepad; on opening, 2 button and 8 axis events marked as the state at the start (kinds `81` and `82`), the triggers at -32767: none of them counted as a press |
| First button; left stick to each side and back; hat left; hat down | Fire, Left, Right, Up, Down, Left, Down, each once |
| Second button, right stick, a trigger | nothing |
| Left stick to 16000 of 32767, then to -17000 | nothing, then Left |
| Unplugged while the reader ran | the reader went on to its end; the device was gone afterwards |

On 2026-12-19 the same was done again with the reader as it is at d36ffb3 (a
device is taken only when the kernel's list of its keys is a gamepad's, and a
stick is held from half of its way until a quarter): found as before, the
same seven presses, and

| Check | Result |
|---|---|
| Left stick to 16000, then to -17000 | nothing, then Left |
| Left stick to 17000, 16000, 17000, 9000, 17000 | Right once |
| Then to 8000, 17000 and back to 0 | Right once more |

The same test with a real gamepad prints its name, its axes and every press for
20 seconds.

A keyboard and a mouse of this computer (Logitech, wireless) have none of the
buttons of a joystick or gamepad in the kernel's list, so they would not be
read if they came as joystick devices; this was checked on their lists, not
with such a device.

## 2026-12-19, started by the `atari` mod, the recorder switched off

The installed window (`~/.local/bin/vs-studio`) was started on this computer's
desktop by the mod's worker (`scripts/vstudio.py linux start` of the mod's
branch `feat/vs-linux`, which is what `/atari vs linux start` runs) as the user
unit `atari-vs-studio-linux`, read, and stopped again with `systemctl --user
stop`. The VS-1680 did not answer that night.

| Check | Result |
|---|---|
| Start with no window open | unit active, one window; `vsctl --json status --now` through the window: link `connecting`, notice "Looking for the recorder." |
| Status 8 seconds later | link `silent`, notice "The recorder is not answering. On its MIDI menu set SysEx Rx and Tx to On, check Device ID, and check both MIDI cables." |
| Start again with the window open | no second window; the same report |
| `vsctl status --now` with the recorder silent | at once, exit 0; `vsctl status` without it waits 15 seconds and ends with 1 |
| The unit stopped | no window left, nothing in the unit's journal but start and stop |

Not seen: the window itself (no screenshot was taken), and any of this with the
recorder answering.

## 2026-12-19, the transport for the first time, song "Tobias01", sync generator Off

Marc agreed to reads and to playing a song with the transport, no recording
and no edits. The song was two notes on channel 1, sent to the recorder's port.
The traffic was watched with `aseqdump` on both of the window's ports.

| Check | Result |
|---|---|
| `vsctl recorder`, alone and through the window | VS-1680, song "Tobias01", 2 songs on the drive, Device ID 17, OUT/THRU Out, SysEx Rx On, Tx On, mixer control C.C., MMC Slave, sync generator Off; identity `41 0E 01`, version `00 00 02 02`; exit 0 |
| Position request `04` while it stands | `42` with the position, then `40`, within 15 ms |
| The same while it winds, forward and back | `42` with the position, then `40`: winding was shown and confirmed |
| The same while it plays | `41 01` ("busy") within 25 ms, no position, every time (3 of 3, later 52 of 52) |
| MMC play `06 03`, stop `06 01`, locate zero `06 44 06 01 ...` | obeyed. A song of 4 s left the recorder at 4.007 to 4.023 s, one of 16 s at 15.986 s |
| Other reads while it plays | answered as always |
| Build 231655c, `vsctl transport play` | DEFECT: the recorder played, but the program waited 1.5 s for each position that did not come, asked for the identity in between, never showed "playing" as confirmed, and `vsctl` ended with "Sent, but not confirmed" |
| The fix (this commit), 2 bars | confirmed after 0.09 s; time counted from 4.01 s on, 0.07 s behind the recorder's own position when it stopped |
| The fix, 8 bars (16 s) | online all the while; 52 position requests, 0.26 to 0.36 s apart, each answered "busy"; 57 other reads, each answered; no identity request; stop confirmed, the recorder's own position 15.986 s; back to zero |

Before the second check the recorder stood at 4.01 s and not at zero, where the
check before had left it. Nothing of these checks moved it there; it is what one
more play of the two-bar song from the window leaves.

## 2026-12-19, a real gamepad

"usb gamepad" at `/dev/input/js0`: 2 axes, 10 buttons, a d-pad that reports
on the two axes with -32767, 0 and 32767 only.

| Check | Result |
|---|---|
| `a_real_gamepad_is_found_and_read`, 90 s | found, stick on axes 0 and 1, no hat; Marc pressed left, right, up, down, button 1, button 2: Left, Up, Right, Up, Down, Fire |
| The extra Up after Left | the pad's own: the raw events of a second run show axis 1 at -32767 twice (120 ms and 330 ms) while left was held, and nothing extra for right, up and down |
| "Button 2" | nothing: only the pad's button 0 was Fire then |
| After that | the reader counts one direction at a time; a test replays this pad's events and gets Left, Right, Up, Down |
| The pad again with that reader (94181c1) | Left, Right, Up, Down, one each |
| Its buttons, raw | the pad is one with A and B: B is button 0, A is button 1, SELECT 8, START 9. So B was Fire and A was nothing |
| After that | the first two buttons are Fire, so A and B both |

The window was not tried with it, and A not again after the last change.

## 2026-12-19, an Akai MIDImix and the recorder

Vendor 09E8, product 0031, port "MIDI Mix MIDI 1", everything on channel 1.
The window was open on song "Tobias01"; Marc moved the controls; a camera
took a picture of the mixer every second; the mixer's messages and the state
of VS Studio were written down with their times.

| Check | Result |
|---|---|
| Numbers of the controls | columns 1 to 4: controllers 16 to 31, four each (three knobs from the top, fader); columns 5 to 8: 46 to 61; MASTER 62; MUTE notes 1, 4, 7 ... 22; REC ARM 3, 6 ... 24; BANK LEFT 25, BANK RIGHT 26, SOLO 27 |
| Lamps | a note with the button's own number, velocity 1 or 127, lights it and 0 puts it out. SOLO did not light |
| Port chosen with `vsctl surface "MIDI Mix MIDI 1"` | exit 0, the lamps left on by an earlier test went out, BANK LEFT lit |
| SEND ALL | 33 messages within 0.07 s, nothing moved on the recorder; the window showed where each control stood |
| Fader 1 from 74 to the top | nothing up to 85, the recorder's value; then it followed, first with 86. Marc saw the outline and the fader that followed |
| MUTE 1, and again | status 65 (play and muted) read back from the recorder after 0.32 s, then 1; the lamp lit and went out |
| REC ARM 2, and again | status 2 read back after 0.34 s, then 1; the lamp lit red and went out. While track 2 was armed the recorder reported tracks 15 and 16 as silent, and as playing after it |
| BANK RIGHT, fader 1 moved by 5, BANK LEFT | the lamps changed over; track 9 (100) kept its level, because the fader at 75 did not pass it |
| Pan knob of column 1 | from 96 to the left: nothing down to 64, then 63 and on to 1; to the right up to 127 |
| FX1 send knob of column 1 | from 97: nothing up to 100, then 101 to 127 |
| Window closed with its X | all lamps out |
| Its USB device switched off in the kernel, and on again | "MIDI Mix MIDI 1 is not plugged in."; the recorder stayed connected; back within 5 s with the lamps right and nothing known of where its controls stand |
| Afterwards | pan and FX1 send of track 1 put back with `vsctl`; all 1540 values of the 26 strips are those from before |

## Gaps / not covered

Of the MIDImix on the real recorder: the columns 2 to 8 except REC ARM 2, the
middle knobs, a control that moved something on tracks 9 to 16, and moves
taken into a song. Tests cover these with the recorder model. The plug itself
was not pulled: see the row above.

Not tried at all: the window with a gamepad on the real kernel device (the
window was tried with a file in its place, the reader with a real gamepad).

Not tried on the real recorder: audio edits and renames, the recorder's MIDI
clock, ports of their own for the D-20, the Juno-60 and a keyboard, loading an
algorithm or a patch, changing a V-Track, restoring a routing, the 3-band EQ,
locators, recording (and what the recorder answers to a position
request then), meters with signal, MTC, unplugging the interface, play started
on the recorder's own panel, and a play of more than 16 seconds. A waveform
was not seen with anything but zeros. Nobody listened: the checks compare
registers and positions. The window was not looked at during these checks.
