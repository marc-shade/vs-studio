# Atari 1040ST and VS-1680 control coverage

The Atari can run the recording workflow inside an open Roland song. Song creation on the VS still needs the recorder panel. On the Atari, Shift+F1 opens Songs. F2 displays the panel procedure, F3 reads the VS song title and drive song count, and F4 creates a separate Atari MIDI session. A successful F4 writes a Standard MIDI File to the next available slot. It leaves the Roland song in place.

## Sources and scope

The original VS-1680 Owner’s Manual has 214 PDF pages. The scanned pages were processed with OCR, then the chapter index, recording instructions and control families were cross-referenced with the later User’s Guide, V-XPANDED supplement and version 2 MIDI Implementation. Printed page numbers below belong to the named edition. A front-panel procedure alone does not establish a MIDI command. [Owner’s Manual](https://static.roland.com/assets/media/pdf/VS-1680_OM.pdf) · [User’s Guide](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf) · [V-XPANDED](https://cdn.roland.com/assets/media/pdf/vs1680.pdf) · [MIDI Implementation](https://static.roland.com/assets/media/pdf/VS1680v2_MIDIImp.pdf)

## Atari controls

| Owner’s Manual | Application mapping |
|---|---|
| Chapter 1, connections, keyboard and ports | SC1224 in ST Medium, mouse on port 0, custom joystick assignments on port 1, and both MIDI cables. Keyboard F1 through F10 are available inside Studio. |
| Chapter 2, GEM input, dialogs and disks | Mouse selection and drag, keyboard shortcuts, typed names and confirmations. The joystick has its own saved actions. The right mouse button shares the joystick fire signal. |
| Chapter 3, windows and files | Open the PRG with its RSC in the same directory. MIDI sessions, mixer and routing files, and joystick maps belong to the Atari volume. GEM provides file operations. |
| Chapter 4, desktop menus and preferences | Save ST Medium on the boot volume. The optional C-drive launcher opens the normal Studio PRG. |
| Chapter 5, applications, and appendices A through D | Application launch, troubleshooting and physical connector information. Interpreting a Studio shortcut and emitting a supported MIDI operation are application responsibilities. |

The Atari and the Roland interpret function keys independently. The Atari owner’s manual describes the programmable keys in chapter 1. Roland’s New Song procedure is in the original Owner’s Manual on p. 58 and the later User’s Guide on p. 51. If the VS soft-key label NEW is hidden, use PAGE on the VS until it appears. [Atari 1040ST Owner’s Manual](https://archive.org/details/1040ST_Computer_Owners_Manual) · [Roland recording procedure](https://cdn.roland.com/assets/media/pdf/VS-1680_UG.pdf#page=51)

## Recorder workflows by chapter

| VS Owner’s Manual | User’s Guide cross-reference | Controls available in Studio | Remaining work or physical action |
|---|---|---|---|
| 1, terminology and signal flow | 1 | Tracks, inputs, V-Tracks, recording buses and FX units have distinct selectors. | Analog input gain, cables, board installation and listening level require bench access. |
| 2, basic operation | 2–3 | Transport, position, eight locator slots, faders, pan and incoming meter data. | Native scene memory, the full marker list, preview and scrub need dedicated controls. |
| 3, multitrack recording | 3–6 | Select V-Track, route input to bus, toggle arm, record, punch out, stop and play. Read and rename the current song. | Create the audio song, choose its recording format and save on the VS. Dedicated automatic punch and loop-point editors remain open. |
| 4, track editing | 10–12 | Edit region boundaries, copy, move, insert, cut, erase, exchange, undo and redo. Read waveform, event count and V-Track name. | Phrase and event list navigation, take-level operations, time compression/expansion and exchange with names need native UI. |
| 5, internal effects | 5–8, 13 | Select unit, patch and algorithm, edit VS8F-2 parameters and return level. Set track/input send level, pan and Off/Pre/Post mode. Assign FX1–4 inserts on tracks, inputs or the master and read back mode, send gain and return gain. | Return-to-bus routing and the complete mastering workflow remain open. Board-dependent patches need physical checks. |
| 6, Zip and external media | 17 | Studio uses the selected VS song and the Atari filing system. | Mount, initialize, copy, optimize and verify recorder drives at the VS. |
| 7, CD-R | 13, 18 | FX parameters include mastering algorithms. | Mastering-track creation, disc authoring, write speed, verification and recover are recorder workflows. |
| 8, MIDI | 9, 15–16 | MMC, MIDI Clock, MTC position, mixer CC, Roland parameter requests and replies, identity, meter return and MIDI sequencing. The setup screen reads seven recorder settings. | Tempo map, sync track, the recorder’s native Automix editor and complete system setup still need coverage. |
| 9, DAT backup | 19 | Standard transport and sync can be used independently. | DAT backup/recover and associated physical connections. |
| 10, compatibility | 20 | The Session page can identify the connected recorder. | Song-format conversion, disk import and export belong to the recorder. Other VS models require their own address maps. |
| 11, session utilities | 8–9, 11–14 | Store Atari fader/pan snapshots and recording-bus templates, capture and replay MIDI automation, read drive song count. | Native scenes, Automix gradation/shift, song library management and the full EZ Routing workflow. |
| 12, global settings | 21 | Read device ID, OUT/THRU, SysEx Rx/Tx, mixer type, MMC mode and sync generator. Select MTC or MIDIclk and request the resulting value. | Footswitch, metronome, deeper sync, display, disk, digital I/O and system preferences. The first four displayed settings are designated panel-only for writes. |
| 13, worked applications | 22–23 | Combining routing, recording, FX control and playback is exercised by the paired test. | External equipment examples need the corresponding equipment. |

V-XPANDED adds mastering tracks, Mastering Tool Kit and speaker modeling, Automix editing, disc backup verification, phrase operations, fader groups and display changes. Studio exposes fader groups and the documented effect catalogue. The expansion’s recorder menus, disc operations and factory DSP sound remain independent verification targets. [V-XPANDED feature summary, p. 5](https://cdn.roland.com/assets/media/pdf/vs1680.pdf#page=5)

## MIDI implementation cross-reference

| Address or message family | Implemented path | Outstanding |
|---|---|---|
| Universal identity, time code, timing clock and MMC | Identify the Roland, follow time, transport, record, punch out, locate by time, recall/store eight locators. | All legal MMC information-field forms, general masked writes and every transport-state transition. |
| Channel voice | Track/input mixer CC, incoming meter stream, channel note capture/playback and FX bank/program selection. | Dedicated scene recall on channel 16, every channel-link interaction and a complete effect NRPN editor. |
| System 00 | Setup reads, sync generator selection, metering and board-status reads. | Additional writable system parameters, tempo map, mastering tracks and panel-only settings. |
| Song 01 | Read/write current title and read song count. Only the name and comment accept DT1 in this family. | Current comment, metadata and directory browsing. The published list has no song-create or front-panel key-injection command. |
| Mixer 02 | Track/input level, pan, EQ, send levels, send modes, phase, solo, mute, fader groups, V-Tracks, recording buses, strip and master insert assignment/gains, and effect return levels. | Channel linking, remaining master controls, return paths and output selectors. |
| Locate 03 | Studio exposes eight MMC locators. The Audio page uses separate local edit marks. | Direct loop/punch points, marker enumeration and editing through the locate parameter block. |
| Effects 04 | Algorithm/parameter catalogue, patch selection and unit read-back. | Factory patch payloads, audible DSP comparison and plug-in-specific protocols. |
| Remote 05 | UI issues 02/03 undo/redo, 04 position, 0A amplitude, 0C/0D V-Track names, 10 event counts and 14–19 region edits. | 00 no-op, 01 abort, 05–09 preview and scrub, 0B raw wave, 0E/0F event lists, 11–13 event operations, 1A time conversion and 1B exchange with names lack dedicated Studio actions. |

Hexadecimal numbers in the table are recorder protocol values. The virtual recorder also understands raw-wave reads and exchange with names. An emulator response alone does not establish a native or physical control. Consult the MIDI Implementation pp. 22–31 for register addresses and grouping, pp. 32–48 for effects and pp. 49–55 for remote operations and responses. [Roland VS-1680 v2 MIDI Implementation](https://static.roland.com/assets/media/pdf/VS1680v2_MIDIImp.pdf)

### Register index

Run the following command against the linked Roland PDF to generate a searchable CSV. The indexer checks that it parsed each printed address row on pp. 22–31, including reserved entries and continuation bytes. The tested manual yielded 604 rows. A row identifies an address in the printed table. Some rows are endpoints of abbreviated ranges, and an algorithm can reuse an address. Use the printed page for widths, enumerations and multi-byte write rules. The separate `vsfx.json` catalogue contains the algorithm-dependent effect fields.

```sh
python3 manual_registers.py VS1680v2_MIDIImp.pdf > VS1680-registers.csv
```

The last column names the corresponding Studio surface or flags a register for review. It describes source coverage. Hardware verification remains separate.

## Reproduce the recording test

Build the C-drive control image and supply your own TOS ROM, STARTGEM program and a stereo 16-bit PCM input containing distinct material on both channels.

```sh
python3 build_studio.py --sidecart-control C
python3 test_boot_recording.py --rom "$TOS_ROM" --disk VSCTRL.ST \
  --startgem "$STARTGEM_PRG" --input-wav "$STEREO_WAV"
```

The test boots from C, exercises the real Atari function-key path, creates a MIDI file, renames the virtual song, checks recorder setup, records and punches out two routed tracks, sets faders, pan and FX, reads back the send mode, tests split L/R inserts and conflicting master assignments, checks playback meters, exits to GEM and compares each dry take to its input channel. It prints the evidence directory containing MIDI traffic, screenshots, the Standard MIDI File and the two mono WAV files.

## Gaps / not covered

This chapter inventory is not a per-register or per-gesture physical certification. In particular, Studio cannot currently create or save a native VS song by MIDI. Complete native Automix, event editing, locates, global settings, effect return routing, mastering and removable-media operations remain open. A real recorder must establish audible effect processing, persistence across a physical song reload, and hardware behavior for each newly mapped control.
