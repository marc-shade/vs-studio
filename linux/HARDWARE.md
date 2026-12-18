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

## Gaps / not covered

The transport, locators, arming, recording, meters with signal, MTC and
unplugging the interface have not been tried on the real recorder.
