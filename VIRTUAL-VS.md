# Hatari and the virtual VS-1680

Run VS Studio on the emulated 1040ST and watch the virtual recorder respond to its MIDI output. The recorder has sixteen track states, an advancing transport counter, a fader for each track and a scrollable packet monitor. From the recorder's perspective, RX comes from the Atari and TX goes to it.

## Start a session

```sh
python3 virtual_vs.py --rom "$TOS_ROM"
```

Double-click `VSTUDIO.PRG` in Hatari's drive A window. The launcher uses your TOS ROM, an emulated 1 MB ST with RGB output, and a private copy of `VSTUDIO.ST`. The disk opens in medium resolution. The two MIDI cables are local named pipes. The terminal prints the directory containing the writable floppy image, transport and track state, MIDI traffic and GEMDOS log. To keep these in a particular location, pass `--run-dir` with an empty directory. For another ROM or release image, use `--rom` and `--disk`.

Click **Play** in the Atari's top row and watch the counter advance in the recorder window. Click **Stop** to hold the counter. On a virtual recorder fader, click or drag to send a CC back and watch the corresponding Atari strip. The two banks cover tracks 1–8 and 9–16. The activity lamps show channel MIDI activity and held notes. The monitor groups timing pulses in the F8 or F1 counter so transport commands and parameter replies remain legible.

In the Atari's **Session** page, choose a numbered **VS store** button and confirm to save the virtual recorder's current position. After moving the counter, click the same number in **VS recall** to return to it. These eight slots are shared with **Store locator** on the virtual recorder and last for the lifetime of its process.

The recorder starts stopped at displayed device ID 17 with a new virtual project. **Clock** sends 120 BPM timing and transport for the Atari's external-clock sequencer. **MTC** sends 30 fps quarter frames for its timecode display. Keep the Atari sequencer on its internal clock for an MTC-only session. The transport and fader controls in either window can exercise the opposite end of the connection.

## Watch track meters from a WAV file

Start the virtual recorder with `--meter-wav` and a 16-bit integer PCM WAV. Channels 1 through 16 map in file order to tracks 1 through 16, each on V-Track 1. To drive track 1, supply a mono WAV.

```sh
python3 virtual_vs.py --rom "$TOS_ROM" --meter-wav "$METER_WAV"
```

Open **Session**, click **Meter TX**, then return to **TRK 1–8**. Click **Zero** and **Play**. The bars alongside the virtual faders show the peak samples at the transport position before fader gain. The Atari receives those readings over MIDI and displays their dB values. Stop, the end of the file, or switching to another V-Track clears the corresponding signal. On a physical recorder, the **IN 1–10** bank also displays returned input levels. Click that tab again to see inputs 9 and 10.

## Record a fader move

To add automation to a saved song, select its slot on the Atari's **Session** page and click **Load**. To keep the original, select a free slot for the new take. Selecting a slot leaves the current arrangement in memory.

Turn **MIDI capture** on, then click **Zero** and **Play**. Move a fader on the virtual recorder while its counter advances. Click **Stop**, turn capture off and click **Save**. The Atari writes the timed fader movements and the current arrangement to the selected slot. Wait for **MIDI session saved.** in the footer before changing slots.

To replay the take, move the fader to a different level while stopped. **Load** the saved slot, click **Zero**, then **Play**. Watch the recorder fader and the MIDI traffic. With the recorder's Clock generator, select **Clock: VS MIDI** on the Atari. With the MTC generator, use the Atari's internal sequencer clock.

## Development and regression checks

```sh
/usr/bin/python3 build_studio.py
/usr/bin/python3 test_virtual_vs.py --rom "$TOS_ROM" --sync Clock
/usr/bin/python3 test_virtual_vs.py --rom "$TOS_ROM" --sync MTC
/usr/bin/python3 test_studio_hatari.py --rom "$TOS_ROM"
```

The paired tests run the same two GUI programs on a private X display. They click transport and record controls, trim a fader with the emulated joystick, edit a V-Track, change routing and an effect parameter, run the MIDI sequencer and inspect the saved mix and MIDI files in the copy of the disk. A separate check moves a virtual panel fader, inspects the Atari framebuffer and checks the wire for an echo. The controller-only suite also exercises malformed replies and save/reload. The tests print the paths to their screenshots and logs.

The interactive pair requires Hatari and Python with Tk. The tests also use Xvfb, Python Xlib, Pillow and mtools. Pass `--xvfb` to the tests if the executable is outside PATH.

## Audio and effects

The WAV supplies signed 16-bit input samples and the initial regions on V-Track 1 of each corresponding channel. Recording writes routed input audio to armed V-Tracks between record strobe and punch-out or stop. The virtual mixer sums the routed file inputs with saturation. The Audio page reads names, region counts and amplitude profiles. Copy, move, insert, cut, erase, swap, undo and redo change the regions used by waveform and meter reads. Virtual edits live for the duration of the run.

The insert model reserves the left and right sides of each unit. Tracks and inputs can share complementary sides. A stereo, series or master insert needs both sides free. Send and return gains round-trip as recorder settings. Exported PCM is dry. The effect model accepts algorithm changes and checks the catalogue limits. It initializes controls to zero or the closest allowed value. Factory patches, actual DSP curves and installed plug-ins require recorder data. The catalogue source is Roland's version 2 MIDI implementation, pages 32 through 48. Pages 48 through 55 specify the audio commands. [Roland MIDI implementation](https://static.roland.com/assets/media/pdf/VS1680v2_MIDIImp.pdf)

Run `/usr/bin/python3 test_vs_edits.py` for MIDI edit and catalogue checks. Use `--workflow audio` on the paired runner for the recording and region-editing workflow. Use `--waveform-wav path/to/file.wav` with `--rom` to compare the MIDI replies and all 64 Atari waveform columns to channel 1 of a 16-bit PCM file. [Release verification](README.md#verification)

## Cold boot and recording from empty tracks

Pass `--input-wav` to start with empty V-Tracks. The WAV supplies the recording inputs. `--meter-wav` additionally preloads V-Track 1 on the corresponding channels. `--song-name` names the virtual song opened for this run. On normal shutdown after recording, the run directory contains the dry recorded regions in `takes/TR01-V01.wav` and the other occupied takes. Use the real recorder to audition the chosen effects.

```sh
python3 build_studio.py --sidecart-control C
python3 virtual_vs.py --rom "$TOS_ROM" --disk VSCTRL.ST --sidecart-control \
  --startgem "$STARTGEM_PRG" --input-wav "$STEREO_WAV" --song-name "Studio Duet"
```

The emulator prepares a private boot C drive with the PRG and RSC in VSSTUDIO, starts in ST Medium and runs your STARTGEM loader. The paired recording gate drives this path and checks the two PCM outputs. [Manual coverage and test command](CONTROL-COVERAGE.md)

## Gaps / not covered

Listening tests, microphone capture, Roland disk formats, factory patch contents and effect DSP require additional equipment or software. Unmapped plug-in parameters and MIDI commands have no emulated response. The virtual recorder loads PCM files and keeps edits in memory. Hardware DIN timing, installed boards and the new region editor still need verification on the physical bench.
