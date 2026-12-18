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
| Registers between the routing of the inputs, `02 09 20` to `02 11 1F` | answered as 0 |
| 108 bytes from `04 00 00`, `04 01 00`, `04 02 00` and `04 03 00` | one message each: Reverb, Delay, Reverb, Delay; unused fields are 0 |
| Return levels, 67 bytes from `02 10 3F` | one message; 100 for all four units; the registers between them are not all 0 |
| Master inserts, 12 bytes from `02 11 16` | one message; all off, send and return at 7 (0 dB) |

## Gaps / not covered

Not tried on the real recorder: the transport, locators, arming, recording,
meters with signal, MTC, unplugging the interface, and the effect of reading the
position ten times a second while it plays or records.
