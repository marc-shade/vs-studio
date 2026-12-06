# VS Studio 1.0.0

VS Studio turns an Atari ST into a mixer, transport controller and MIDI sequencer for the Roland VS-1680. It runs in ST Medium on an SC1224 color monitor. The Roland records the audio. The Atari controls the session and saves MIDI performances, mixer snapshots, routing templates and joystick assignments.

![VS Studio track mixer in Hatari](TRACKS-HATARI.png)

## Run it on an Atari

1. Download `VSTUDIO.ST` and `SHA256SUMS` from the [1.0.0 release](https://github.com/marc-shade/vs-studio/releases/tag/v1.0.0). On Linux, run `sha256sum -c SHA256SUMS` in the download folder.
2. Mount the 720 KiB image as drive A in SidecarTridge Drives Emulator, or write it to a double-density floppy. Select Medium in GEM and open `A:\VSTUDIO.PRG`. Keep `VSTUDIO.RSC` beside the program.
3. Connect Atari MIDI OUT to Roland MIDI IN and Roland MIDI OUT/THRU to Atari MIDI IN. On the VS set Device ID to 17, MIDI Thru to Out, SysEx receive and transmit to On, MMC to Slave and Mixer Control Type to C.C.
4. With an existing song on the recorder, click **Play** and **Stop**. In **Session**, enable **Meter TX** to display incoming playback levels on **Tracks**.

Arm and mute tracks, select V-Tracks, edit regions and parameters, or record fader moves with the mouse. Use **Session → Joystick** to assign transport, fader, pan and locator actions to the stick in port 1. The mixer reads physical fader moves back from the recorder. [Studio controls and recording guide](STUDIO.TXT) · [MIDI command reference](MIDI-COMMANDS.md)

## Build on Linux

The build requires Python 3, GNU `m68k-linux-gnu` GCC and binutils, mtools and `cmp`. From the repository root run

```sh
python3 build_studio.py
```

The build creates `VSTUDIO.PRG` and a fresh `VSTUDIO.ST`. The disk includes the GUI, effects catalogue, text-mode remote, guides and GEM desktop configuration. The 68000 startup and packaging tools in `atari-runtime/` come from [atari-1040st-mod](https://github.com/marc-shade/atari-1040st-mod/tree/7913c0cb4b1ddfbc3a89623e1919ad9e4f1fd62d/atari). Their license is included in that directory.

## Verification

Set `TOS_ROM` to the path of your own Atari TOS image. With Hatari, Xvfb, Tk, Pillow and Python Xlib installed, run the paired recorder tests or launch the two applications interactively.

```sh
python3 test_vs_edits.py
python3 test_virtual_vs.py --rom "$TOS_ROM" --sync Clock
python3 virtual_vs.py --rom "$TOS_ROM"
```

The paired test boots GEM, opens the native program from drive A, clicks its controls, inspects both MIDI directions and reads back the recorded waveform and saved MIDI files. The virtual recorder accepts a 16-bit PCM WAV for signal and waveform tests. [Virtual recorder guide](VIRTUAL-VS.md)

On a physical 1040ST and VS-1680, the operator confirmed Play and Stop, mixer changes in both directions, playback meters rising and falling, and mouse and joystick control after a physical fader move. The disk's program, effects resource and text remote were compared byte for byte with the hardware-tested copies.

## Gaps / not covered

A full record, punch-out, save and reopen session on the physical VS-1680 and a sustained hardware stability run remain open. The virtual recorder models MIDI and PCM regions in memory. Factory effects DSP and VS8F-3 plug-in editing are outside its coverage. The Atari sequencer supports format 0 MIDI files with a single tempo, 4/4 time, 24 PPQN, up to 128 bars and 4,096 events.
