# SidecarTridge Drives on Linux

Run the same 68000 cartridge program used on the bench, boot TOS, and operate GEM with the desktop accessory. The emulator runs the Drives C code as a native plugin. A Linux pseudo-terminal connects the production GEM command dispatcher to its ordinary host client. The Atari reads A: through Hatari's floppy controller and C: through the emulated SidecarTridge.

## Build

Use a C compiler, CMake, Git, Python 3, pkg-config, SDL2 and the development files for zlib, libpng, GLib and libslirp. The desktop check also needs mtools, Pillow, the bench's Atari codec and an operator-supplied ROM. From the VS Studio control checkout, run the following with the file locations for your bench.

```sh
python3 sidecart/linux/build.py --guest "$ATARI_CART_BIN" --output "$DRIVES_BUILD"
"$DRIVES_BUILD/emu/emumd/hatari/build-hatari.sh" "$HATARI_SOURCE"
```

The first command requires a new output directory. It pins the Drives port to `586dcdf6609c`, applies the local Drives patch and builds `build/drives-emulator.mdfw`. It checks every supplied guest byte against the compiled plugin and records both hashes in `build/guest.json`. The matching upstream Hatari revision is `4782ad730fdf`. Its debugger can capture the Atari CPU even when the GEM accessory stops answering. [Upstream firmware port](https://github.com/sidecartridge/md-drives-emulator/pull/45) · [EmuMD](https://github.com/neilrackett/emumd)

## Run the physical desktop comparison

Use the six-file VS Studio release floppy, a native 640×200 screenshot of its fully drawn A: directory on the 1040ST, and the same GEMCTL.ACC version used on the bench. The accessory must support the crash query. Pass the release's TRACKS-HATARI.png to also test launching Studio and changing pages.

```sh
python3 -m sidecart.linux.gem_cycle \
  --hatari "$HATARI_SOURCE/build/src/hatari" --firmware "$DRIVES_BUILD" \
  --tos "$TOS_ROM" --disk "$RELEASE/VSTUDIO.ST" --accessory "$GEM_ACC" \
  --bench "$ATARI_BENCH" --reference "$ATARI_DIRECTORY_PNG" \
  --studio-reference "$RELEASE/TRACKS-HATARI.png" \
  --rounds 10 --capture video --work "$NEW_RESULTS"
```

Each run creates private flash and SD images, mounts the release floppy read-only, and cold-boots a 1 MiB ST. The check waits for GEM's own accessory polls, closes and reopens A:, compares the complete filename row with the physical screenshot, then checks both file selections by their visible highlights. It reads the TOS crash record before the first and after the last cycle. The optional Studio check opens the program from GEM, presses 2 and 1 through Hatari's keyboard, and checks the title and active tab on each resulting screen.

Build with `build.py --trace-protocol` to record ROM3 parser timeouts and checksum errors. Timeout records include the command, consumed bytes, declared size, time since the header and time since the previous sample. These timestamps refer to the emulated firmware clock.

Use `--capture video` to observe the framebuffer through Hatari. Use `--capture usb` to have the Atari write and send each 32,034-byte screenshot through the cartridge after Hatari shows that GEM has redrawn the labels. Use `--capture usb-immediate` to exercise requests during a redraw. All modes send the mouse commands through the cartridge. Specify a fresh results directory for each run. Real-time operation is the default. `--fast-forward` accelerates Atari and firmware time relative to the Linux client's retry clock.

The run saves screenshots, hashes, guest acknowledgements and firmware counters in its results directory. On failure it also requests the 68000 registers and disassembly in `hatari.log`, the 108-byte TOS fault record in `fault.bin`, the display in `failure.png` and the retained drive-call history in `events.jsonl`. The debugger can retrieve the TOS fault record independently of the accessory. Keep GEMDOS tracing off when running this comparison. In the pinned Hatari fork it substitutes Hatari's cartridge header, which bypasses the Drives boot entry.

## Watch the three systems

Build a separate host plugin with `build.py --watchdog --trace-protocol`. Use the same `gem_cycle` arguments above with `--rounds 1` and omit `--studio-reference` for the desktop and firmware fault gates. To exercise the Studio polling watchdog, supply a remote-enabled six-file Studio image, its Tracks reference and `--watchdog-gate` together. Each run needs a fresh output directory.

| Gate | Independent evidence |
| --- | --- |
| `--watchdog-gate` | Pauses the relay and combined Hatari/plugin process individually, then suspends the Linux observer. Checks systemd's watchdog restart. A deliberate 68000 divide exception must appear at the expected instruction in the CPU trace. Finally parks the Atari CPU and checks that Linux and the firmware still report progress. |
| `--watchdog-gate --peer-ssh "$LOCAL_SSH_ALIAS"` | Adds a separate process that fetches the supervisor status over an already authenticated SSH connection. It detects when the supervisor file stops advancing and when it resumes. Use an SSH alias for the machine running this gate. |
| `--pico-watchdog-gate` | Pauses the firmware application thread inside the native plugin. An independent timer requests a cartridge reboot. A guest-only warm reset re-enters Drives setup. The gate compares the retained command and feed time with the pre-reset trace and watches through a second interval for a repeat reset. |

Hatari writes its full CPU exception trace to `cpu-exceptions.log.gz`. `cpu-faults.jsonl` indexes vectors 2 through 9 with line numbers, and `cpu-vectors.json` counts the observed vectors. The Linux supervisor stores the latest status atomically and writes a separate event on each state transition. Each incident includes up to 32 preceding Pico reports. The relay retains its own byte-level log. The optional peer stores its own timeline. A missing SSH connection and a stalled remote observer have distinct states.

To watch an existing relay, enable its existing `--pico-stats` option and supply its private log path. Start the supervisor in the foreground or under a systemd user unit with `Type=notify`, `WatchdogSec` and `Restart=on-failure`. Choose `--expect gem` when the desktop accessory should be polling, `--expect studio` inside Studio, or `--expect auto` to watch the transport without requiring one application to own the desktop.

```sh
python3 -m sidecart.supervise --log "$RELAY_LOG" --state "$STATUS_DIR" --expect gem
python3 -m sidecart.peer_watch --host "$RELAY_SSH_HOST" --status-file "$REMOTE_STATUS_JSON" --state "$PEER_DIR"
```

The host defaults are six seconds without relay or Pico activity and 45 seconds without a poll from the expected guest. The Pico watchdog build records missing relay heartbeats after 30 seconds and missing guest polls after 45 seconds, once that source has been seen. These are observations. Only a failure of the firmware runtime loop to feed the device timer for eight seconds requests a device reset. After a recorded expiry or hard fault, the firmware holds the watchdog disabled and reports the saved state through `{"diag":3}`. Its retained words are volatile across loss of power. The Cortex-M0 handler captures the stacked PC and LR when the stack frame lies inside SRAM. An invalid frame leaves both values zero. The hook is installed for core 0 when its vector table is writable.

Use `sidecart/build_firmware.py --watchdog` with the usual pinned SDK configuration to cross-build the opt-in RP2040 package. The output includes the ELF, linker map and raw binary under `symbols/`. Keep those files with the corresponding UF2 hash for address lookup. The separate USB and Wi-Fi variants have distinct application IDs. The following offline check executes the linked fault handler with main, process, boundary and invalid stacks. It requires Unicorn and pyelftools.

```sh
python3 sidecart/linux/check_arm_fault.py "$FIRMWARE_PACKAGE/symbols"
```

## Recover a TOS crash record before GEM starts

Build a new writable diagnostic image from a release floppy with no AUTO folder. Its sole AUTO application, CRSAVE, copies TOS 1.x's 108-byte record at $380 in supervisor mode before opening any files. A clean cold boot leaves the disk alone. On a boot with a valid record, CRSAVE writes the next available CRASH000.BIN through CRASH999.BIN on A:. It closes and reads the temporary file back before renaming and checking the final copy. Rerunning it with the same record preserves the existing file. A partial write is kept for inspection. A warm reset may preserve the record long enough to archive it. The observed exception can predate the incident under investigation.

```sh
python3 -m diagnostics.build_crsave "$RELEASE/VSTUDIO.ST" "$NEW_IMAGE"
python3 -m diagnostics.check_crsave "$HATARI" "$TOS_ROM" "$NEW_IMAGE" "$NEW_RESULTS" --fault bus
```

Use separate result directories for `--fault address` and `--fault illegal`. The test adds a second AUTO program to a private copy of the image, takes a debugger snapshot of the TOS record, warm-resets twice, and compares the saved file with all 108 original bytes. Use `--prior-record` with an archived record from a different exception to check that both an earlier crash and an interrupted write survive a new crash. The image produced by the builder contains only the recovery utility in AUTO.

## Gaps / not covered

Linux models the cartridge address space, firmware loop and file operations. RP2040 pin timing, cartridge contacts, the physical floppy mechanism, USB electrical behavior and intermittent Atari RAM faults require bench measurements. The native port uses the host filesystem for the SD card. A desktop pass establishes behavior for the named ROM, media, capture mode and run length. The physical four-bomb crash still needs a fault record from that occurrence.

The EmuMD port executes firmware C on the host and models timer expiry. The Cortex-M0 instruction test exercises the linked fault handler separately. Watchdog reset wiring, retention through the real Booster boot sequence, interrupts on a physical Pico, loss of host power, and recovery on a damaged physical floppy require separate tests. A CPU that stops before entering an exception handler can leave no fresh TOS record.
