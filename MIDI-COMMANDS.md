# Roland VS recorder MIDI commands for the Atari ST

For the bench VS-1680 with Device ID 17 on its display, the MMC Stop packet is `F0 7F 10 06 01 F7`. The device address on the wire is the display setting minus one. An address of `7F` reaches every listening MMC unit. The examples below use the individual address. All packet bytes are hexadecimal. [Roland device addressing, PDF p. 35](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=35) · [Roland Stop definition, PDF p. 54](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=54)

## Transport and position

| Operation | Complete packet for Device ID 17 | Atari remote |
|---|---|---|
| Stop | `F0 7F 10 06 01 F7` | S, main menu |
| Play immediately | `F0 7F 10 06 02 F7` | |
| Play after any locate completes | `F0 7F 10 06 03 F7` | P |
| Fast forward | `F0 7F 10 06 04 F7` | F |
| Rewind | `F0 7F 10 06 05 F7` | W |
| Record on armed tracks or punch in | `F0 7F 10 06 06 F7` | R, then Y |
| Punch out and continue playback | `F0 7F 10 06 07 F7` | O |
| Recall locator 1 | `F0 7F 10 06 44 02 00 08 F7` | 1 |
| Recall locator 8 | `F0 7F 10 06 44 02 00 0F F7` | 8 |
| Store current VS position in locator 1 | `F0 7F 10 06 4C 02 08 01 F7` | VS Studio, Session / VS store 1 |
| Store current VS position in locator 8 | `F0 7F 10 06 4C 02 0F 01 F7` | VS Studio, Session / VS store 8 |

Locators 1 through 8 use consecutive field numbers `08` through `0F`. For a timecode locate, send `F0 7F 10 06 44 06 01 hr mn sc fr sf F7`, substituting the five MMC time fields for hour (including frame-rate bits), minute, second, frame and subframe. The implementation also lists MMC Reset (`0D`), Write (`40`), Masked Write (`41`) and Move (`4C`). The latter three take parameters. Track record-ready uses information field `4F`. The VS-1680 fast-forward detail on p. 54 repeats the deferred-play byte. The command summary on p. 57 gives fast forward as `04`, consistent with the VS-890 and VS-1824 summaries. [VS-1680 packet formats and summary, pp. 54–57](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=54) · [VS-1824 locate formats, p. 125](https://cdn.roland.com/assets/media/pdf/VS-1824_1824CD_AP.pdf#page=125)

### Model coverage

The following model-specific tables list the seven basic transport commands above as recognized. Roland lists a smaller set of commands the recorder sends from its own panel. Links point to PDF pages, which can differ from printed page numbers in combined manuals.

| Recorder | Command reference |
|---|---|
| VS-840 / 840S, VS-840EX, VS-840GX | [840 / 840S](https://cdn.roland.com/assets/media/pdf/VS-840_840S_OM.pdf#page=173) · [840EX](https://cdn.roland.com/assets/media/pdf/VS-840EX_OM.pdf#page=229) · [840GX](https://cdn.roland.com/assets/media/pdf/VS-840GX_OM.pdf#page=241) |
| VS-880EX, VS-890, VSR-880 rack | [880EX appendix, Roland manual mirrored in Spanish](https://casaveerkamp.net/archivos/VS-880EX_%28Apendices%29.pdf#page=116) · [890](https://static.roland.com/assets/media/pdf/VS-890_AP.pdf#page=125) · [VSR-880](https://cdn.roland.com/assets/media/pdf/VSR-880_OM.pdf#page=263) |
| VS-1680, VS-1880, VS-1824 / 1824CD | [1680](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=57) · [1880](https://cdn.roland.com/assets/media/pdf/VS-1880_AP.pdf#page=126) · [1824 / 1824CD](https://cdn.roland.com/assets/media/pdf/VS-1824_1824CD_AP.pdf#page=126) |
| VS-2000CD, VS-2400CD, VS-2480 V2 / 2480CD | [2000CD](https://cdn.roland.com/assets/media/pdf/VS-2000CD_AP.pdf#page=99) · [2400CD](https://cdn.roland.com/assets/media/pdf/VS-2400CD_AP.pdf#page=143) · [2480 V2 / 2480CD](https://cdn.roland.com/assets/media/pdf/VS-2480V2_AP.pdf#page=118) |

For the original VS-880, Roland's application guide confirms external MMC transport and track record-ready control. The reference above uses model-specific command tables for exact byte coverage. [VS-880 Application Guide, PDF p. 62](https://static.roland.com/assets/media/pdf/vsappgd2.pdf#page=62)

## Track mixer

Select C.C. for the recorder's mixer control type. These controller numbers are **decimal**, for track mixer strips 1–16 on MIDI channels 1–16.

| Model | Track status | Track fader | Track pan |
|---|---:|---:|---:|
| VS-1680, VS-1824 | CC3 | CC7 | CC10 |
| VS-2000CD, VS-2400CD, VS-2480 V2 | CC35 | CC39 | CC42 |

On the VS-1680, track 1 at maximum level is `B0 07 7F` and track 1 centered is `B0 0A 40`. With the transport stopped, `B0 03 00` mutes, `B0 03 20` selects playback, `B0 03 40` selects record-ready and `B0 03 60` selects source monitoring. Playback and recording restrict which status changes the VS accepts. With Channel Link on, send to the odd-numbered strip. [VS-1680 mixer chart and status transitions, pp. 25–26](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=25) · [VS-1824 mixer chart, p. 82](https://cdn.roland.com/assets/media/pdf/VS-1824_1824CD_AP.pdf#page=82)

On the VS-2480 V2, the equivalent track 1 level packet is `B0 27 7F`. CC7 on channel 1 addresses the input mixer instead. Track-status values differ too. While stopped, the 2480 uses decimal 0–41 for off, 42–83 for record-ready and 84–127 for play. Use the model chart for tracks above 16. [VS-2000CD, p. 58](https://cdn.roland.com/assets/media/pdf/VS-2000CD_AP.pdf#page=58) · [VS-2400CD, p. 101](https://cdn.roland.com/assets/media/pdf/VS-2400CD_AP.pdf#page=101) · [VS-2480 V2, p. 89](https://cdn.roland.com/assets/media/pdf/VS-2480V2_AP.pdf#page=89)

## VS-1680 connection and bench result

On the 1040ST running VS Studio from the Fedora-written floppy, Marc confirmed that clicking Play started the VS-1680 counter and clicking Stop held it. Marc observed the recorder directly. The bench camera showed the Atari screen.

On December 6, 2026, VS Studio running from the Fedora-written floppy on the physical 1040ST received a Roland identity reply from the bench recorder. After Marc used Session → Identify, the SC1224 showed “Roland identity received. Device selected.” and MMC device 17. This confirms a request and reply over both MIDI cables.

Connect Atari OUT to VS IN and VS OUT to Atari IN. For Atari transport control, select MMC SLAVE on the recorder and Device ID 17. For replies, use MIDI Thru = Out and enable SysEx.Rx and SysEx.Tx. For the remote's clock test, use Sync Source INT and Sync Gen MIDIclk with a song tempo map. The Atari asks for identity with `F0 7E 7F 06 01 F7`. A Roland identity reply contains `06 02 41` after the device address. [VS-1680 identity, p. 36](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=36) · [Roland's setup example, pp. 204–207](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=204)

On the physical Atari, Marc observed Play and Rewind operate the recorder and reported a missed manual Stop. The camera then showed the built-in C/Y test receiving Start or Continue, timing clocks and Stop. On the subsequent manual playback test, Marc confirmed that tapping S stopped the advancing counter on the recorder. The return-direction real-time bytes are `FA` / `FB`, `F8` and `FC`. The last one reports a timing stop to the Atari. The Atari sends the six-byte MMC packet to stop the recorder. Hatari captured that packet for both S and the automatic test. [VS-1680 clock messages, p. 35](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=35)

In Hatari running TOS 1.00, the bench floppy's remote recognized an injected Roland identity reply on a quiet input. After 320 timing clocks had arrived at the menu, it missed the same reply. The revised `ROLAND.ST` drains pending MIDI before sending its inquiry. It recognized device 17 in both cases, rejected another manufacturer's reply, and reported silence when the only Roland reply had arrived before the request.

## Transport return timing

With the recorder stopped and Sync Gen set to MIDIclk, choose **L** in the text remote's main menu and confirm with **Y**. Each of three trials times MMC Deferred Play to the first returned Start or Continue, then MMC Stop to the first returned Stop. The Atari measures from the send call, in 5 ms increments. The result includes both MIDI directions and each device's processing time. Audio onset requires a separate measurement.

The remote drains queued input before each command. It ignores timing clocks when looking for transport replies, sends Stop after every Play attempt, and ends the test early on a missing reply. The results stay on screen until a keypress. [VS-1680 clock messages, p. 35](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=35)

## Reported MIDI model

Studio sends an addressed Universal Identity Request when it starts. Session displays the responding device ID and advertised MIDI model. Identify repeats discovery using the all-call address. Unknown identities retain the hexadecimal manufacturer or Roland family and member values. An inquiry with conflicting replies reports multiple devices. The round trip runs from the send call to parsing the reply and has 5 ms resolution.

A VS-1680 advertises family bytes `0E 01` and member `00 00`. The VS-1880 and VS-1824 can advertise the same identity in compatibility mode. Their other setting uses `2A 01`, so Studio displays “VS-1880 / VS-1824” for that reply. The mixer and deep editor use the VS-1680 control map. [VS-1680 identity, p. 36](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=36) · [VS-1824 identity and both compatibility settings, p. 97](https://cdn.roland.com/assets/media/pdf/VS-1824_1824CD_AP.pdf#page=97)

Other reported identities in the decoder cover VS-880EX, VSR-880, VS-890, VS-2000, VS-2400CD and VS-2480 families. [VS-890 identity table](https://static.roland.com/assets/media/pdf/VS-890_AP.pdf#page=96) · [VSR-880 MIDI implementation](https://cdn.roland.com/assets/media/pdf/VSR-880_OM.pdf) · [VS-2000](https://cdn.roland.com/assets/media/pdf/VS-2000CD_AP.pdf) · [VS-2400CD](https://cdn.roland.com/assets/media/pdf/VS-2400CD_AP.pdf) · [VS-2480 V2](https://cdn.roland.com/assets/media/pdf/VS-2480V2_AP.pdf)

## Native track recording surface

VS Studio uses the single transport and recorder integration of Logic VS, with an eight-strip recording view tailored to the SC1224. The Cubase arrange page is the reference for navigating bars by track, and Master Tracks Pro is the reference for editing notes on a separate grid. Datasonics VS Pro Studio is a reference for future VS audio editing. Marc selected Dr. T’s KCS / X-oR and Steinberg Pro-24 as references for compact color controls. [Roland sequencer integration guide](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=205) · [Cubase on the ST](https://www.worldradiohistory.com/Archive-All-Music/Music-Technology/Music-Technology-1990-02.pdf#page=46) · [Master Tracks Pro manual](https://www.exxosforum.co.uk/atari/mirror/tamw/mtpro.html) · [Datasonics manual](https://datasonics.com.au/images/mmresources/VS_Pro_Studio_Manual.pdf#page=16)

The VS-1680 Roland data-transfer model ID is `00 0E`. Its device ID for panel setting 17 is `10`. RQ1 uses command `11`, three address bytes and three size bytes. DT1 uses command `12`, three address bytes and the data. The checksum makes the low seven bits of the sum of address, size/data and checksum zero. A receiver validates the device and model, checksum and end of packet before applying any state. Allow at least 25 ms between writes. [Roland data transfer, p. 36](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=36)

| VS-1680 operation | Bytes in hexadecimal |
|---|---|
| Read all 16 track faders | `F0 41 10 00 0E 11 02 06 20 00 00 10 48 F7` |
| Read all 16 track pans | `F0 41 10 00 0E 11 02 06 60 00 00 10 08 F7` |
| Enable outgoing level meters | `F0 41 10 00 0E 12 00 06 55 01 24 F7` |
| Read the 16 track sends to recording bus 1 | `F0 41 10 00 0E 11 02 07 20 00 00 10 47 F7` |
| Set track 1 send to recording bus 1 on | `F0 41 10 00 0E 12 02 07 20 01 56 F7` |

Track and input levels occupy adjacent ranges beginning at `02 06 20` and `02 06 30`. Track pan starts at `02 06 60`. The effect unit blocks begin at `04 00 00` through `04 03 00`. Parameter definitions depend on the active algorithm. The track fader displays the actual 0–127 value. The separate incoming meter uses the VS meter dB table. [Roland meters and CC map, p. 25](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=25) · [Mixer address map, p. 39](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=39) · [Effects map, pp. 43–44](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=43)

On the return cable, `AF mm ll` carries a meter ID and level. Track IDs run from `00` through `0F` and input IDs from `10` through `19`. The level uses a nonlinear scale. For example, `AF 10 35` reports −0.25 dB on input 1 and `AF 19 1B` reports −12.5 dB on input 10. [Roland VS-1680 Appendices, p. 25](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=25)

On the earlier mixer build using TOS 1.00 and 1 MB in Hatari, `test_studio_hatari.py` completed 21 checks with exit 0. Mouse drag produced intermediate and endpoint fader values. Joystick fire and the right mouse button each sent one addressed Play or Stop per press. The gate also reloaded MIDI notes and mixer snapshots from the emulated floppy. A separate full read of the physical USB floppy matched all 1,440 sectors of `VSTUDIO.ST` (SHA-256 `827c6eb90e7cb0cefb08379350354fe7b8a825c68eb51890fdbceeddc7ab5995`).

## V-Track selection

On December 6, 2026, Marc clicked Read on the physical 1040ST and then opened the second bank. Both banks showed Play and V-Track 1 for every track. The selected-track header showed Active 1 on tracks 1 and 9. The footer still said “Reading track status and active V-Tracks.” after the grid filled. This checked the recorder's current selections without changing the song.

The Takes page reads all 16 track statuses and all 16 active V-Tracks with one RQ1 at `02 00 00` for 32 bytes. The active V-Track for tracks 1 through 16 occupies `02 00 10` through `02 00 1F`. Values `00` through `0F` select takes 1 through 16. With the recorder stopped, Apply sends one DT1 and requests that byte back from the recorder. The grid shows the returned value in cyan and the user's selection in amber. [Roland mixer parameter map, p. 38](https://cdn.roland.com/assets/media/pdf/VS-1680_AP.pdf#page=38)

The Takes build passed 36 checks in `test_studio_hatari.py` with TOS 1.00, 1 MB and RGB output. Returned MIDI packets drove the grid, including a case where the recorder reply differed from the requested take. A separate read-back of the TEAC floppy matched all 1,440 sectors of the release image (SHA-256 `5861ca6689e93ba55b3c9a8db54bc4b6c5075e4dacb101c73dbccedcd6bca470`). The reader retried four track reads. Physical V-Track selection awaits the recorder bench test.

## Version 2 controller

Input EQ and send parameters use CC 71 through 87 on channels 1 through 10. Track EQ and sends use CC 12 through 28. The editor reads the selected source through Roland RQ1. Parameter changes and unsolicited replies update the corresponding strip. [Roland MIDI implementation, pages 1 and 25 through 30](https://static.roland.com/assets/media/pdf/VS1680v2_MIDIImp.pdf)

Effect units occupy blocks `04 00` through `04 03`. The editor reads the algorithm and patch name, requests a selected field, and sends parameter pairs with a Roland checksum. It preserves the adjacent byte when changing a packed Mastering Tool Kit control. Region commands use DT1 at `05 00 00`. These use 16-sample blocks for time and a track plus V-Track for the source and destination. [Roland MIDI implementation, pages 32 through 55](https://static.roland.com/assets/media/pdf/VS1680v2_MIDIImp.pdf)

The Guitar Multi algorithms share a compressor Tone control. The catalogue uses the signed range from the algorithm reference, −50 to +50. [VS-1680 Appendices, Guitar Multi 1](https://roland.manymanuals.com/musical-instruments/vs-1680/user-manual-29078/87)

## Gaps / not covered

The bench test used the VS-1680. The cause of the earlier missed Stop is unresolved. Recording and punch-in on a physical VS-1680, and operation on other recorder models, still need testing. Physical playback, faders and meter results for this release are in the [release verification](README.md#verification). The tables cover transport and selected mixer controls. Effects, routing and parameter dumps have separate model-specific maps.
