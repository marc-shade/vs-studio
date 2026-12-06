# Live Studio control

The private control disk boots from the emulated A: drive. For local mouse, keyboard and MIDI, load VSTUDIO.PRG in ST Medium. Session (4) shows the reported MIDI model, the replying device ID and the measured identity round trip in milliseconds. Identify broadcasts another inquiry. Studio measures from sending the inquiry to parsing the complete reply using the Atari's 200 Hz clock.

For Linux control, the separate Pico W firmware adds a USB serial port during emulation. Enable GEMDRIVE on the letter used to build the disk. Its setup menu continues to offer USB mass storage. The emulator writes its own mailbox in the VSCTRL subdirectory of the chosen GEMDRIVE root. The serial port accepts three operations. A shell, Codex and Claude Code can invoke the same client.

```sh
python3 build_studio.py --sidecart-control C
python3 sidecart/control.py --tty /dev/ttyACM0 state
python3 sidecart/control.py --tty /dev/ttyACM0 arrange
python3 sidecart/control.py --tty /dev/ttyACM0 tracks
```

Substitute the tty allocated to the cartridge. Each successful command prints a JSON reply from Studio with the selected page, mixer desk and strip, and sequencer bank and track. A page change is available from Tracks or Arrange and returns busy during a confirmation. Exit status 2 means Studio declined the action. Exit status 1 means the exchange failed. Following a timeout, query state before issuing another page selection.

## Firmware and emulation

```sh
python3 sidecart/build_firmware.py --output /path/to/new/output
python3 test_studio_hatari.py --disk VSCTRL.ST --rom /path/to/tos.img --identity
python3 test_studio_hatari.py --disk VSCTRL.ST --rom /path/to/tos.img --sidecart-control
python3 test_virtual_vs.py --disk VSCTRL.ST --rom /path/to/tos.img --sync Clock
```

The firmware builder uses the pinned Drives Emulator v1.2.0 tag, vasm, vlink, the Arm bare-metal toolchain, CMake and Pico SDK dependencies. It accepts the existing PICO_SDK_PATH, PICO_EXTRAS_PATH and FATFS_SDK_PATH when their revisions match the upstream submodules. PICOTOOL_OVERRIDE_DIR can point to an installed picotool. The output contains a Booster manifest and UF2 with a separate app UUID. The builder checks every UF2 block against the linked binary and application flash range.

The running desktop client sends a canonical JSON line containing a random request ID. The Pico validates the complete line, publishes the request through FatFs and returns a reply with the matching ID. The Atari polls every 50 guest ticks, skips pre-launch requests and services normal input between polls. A repeated USB request reuses the same ID. In firmware, an idle request-file open returns immediately before accessing the card. The physical MIDI ports operate independently of the USB polling interval.

The Hatari control gate runs the same C request dispatcher with a POSIX serial and filesystem adapter. It boots the Atari program, checks the rendered pages, sends local input, exercises prompt handling, monitors virtual VS-1680 MIDI traffic and measures Linux-injected Play and Stop keys to virtual recorder dispatch.

For a standalone installation, copy the matching UF2 and JSON files to the microSD card's `/apps` directory and select the new app in Booster. Keep the stock Drives Emulator installed to return to its original settings. Use a separate `.ST.RW` disk image when saving Atari sessions on the emulated floppy. [SidecarTridge firmware packaging](https://docs.sidecartridge.com/sidecartridge-multidevice/programming/)

On the physical bench, Booster listed the separate app and the SC1224 displayed its `v1.2.0-vsctl1` setup screen. Its first setup used GEMDRIVE C: and an empty drive A. Press Space during the countdown, press A to select the control image, then press E to reach GEM. Connect the Pico USB cable to Linux and open the control build of VS Studio.

Linux bound `cdc_acm` to `cafe:4001`. At the GEM desktop the physical cartridge returned a matching `expired` reply to `state`. The client's default six-second timeout allows that reply to arrive after the five-second guest deadline.

The 1040ST also ran the control build from `C:\VSSTUDIO\VSTUDIO.PRG` with `VSTUDIO.RSC` alongside it and GEMDRIVE C: mapped to `/hd`. In ST Medium, ai-lab sent `state`, `arrange`, `tracks` and `state` through `/dev/ttyACM0`. All four client invocations exited 0. Studio reported Tracks, Arrange, Tracks and Tracks, with strip 1, bank 1 and track 1 throughout. Marc confirmed the change on the Atari and the camera showed the Tracks mixer afterward. The bench used `sudo -n` to open the serial device.

## Gaps / not covered

Physical GEMDRIVE latency and sustained hardware stability still need measurement. Hatari uses its GEMDOS folder adapter and a pseudo-terminal. It warns about incomplete hard-drive functionality on TOS 1.00. The VM tests exercise the file operations this control path uses. An identity round trip includes the recorder sending a reply. A fader action or MMC transport command has different timing.
