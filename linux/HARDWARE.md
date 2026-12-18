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

## Gaps / not covered

Not tried on the real recorder: audio edits and renames, loading an algorithm or a patch, changing a
V-Track, restoring a routing, the 3-band EQ, the transport, locators, arming,
recording, meters with signal, MTC, unplugging the interface, and the effect of
reading the position ten times a second while it plays or records. A waveform
was not seen with anything but zeros. Nobody
listened: the checks compare registers.
