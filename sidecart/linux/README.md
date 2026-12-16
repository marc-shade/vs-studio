# SidecarTridge Drives on Linux

Run the same 68000 cartridge program used on the bench, boot TOS, and operate GEM with the desktop accessory. The emulator runs the Drives C code as a native plugin. A Linux pseudo-terminal connects the production GEM command dispatcher to its ordinary host client. The Atari reads C: through the emulated SidecarTridge. By default, A: uses Hatari's floppy controller.

## Build

Use a C compiler, CMake, Git, Python 3, pkg-config, SDL2 and the development files for zlib, libpng, GLib and libslirp. The desktop check also needs mtools, Pillow, the bench's Atari codec and an operator-supplied ROM. From the VS Studio control checkout, run the following with the file locations for your bench.

```sh
python3 sidecart/linux/build.py --guest "$ATARI_CART_BIN" --output "$DRIVES_BUILD"
"$DRIVES_BUILD/emu/emumd/hatari/build-hatari.sh" "$HATARI_SOURCE"
```

The first command requires a new output directory. It pins the Drives port to `586dcdf6609c`, applies the local Drives patch and builds `build/drives-emulator.mdfw`. It checks every supplied guest byte against the compiled plugin and records both hashes in `build/guest.json`. The matching upstream Hatari revision is `4782ad730fdf`. Its debugger can capture the Atari CPU even when the GEM accessory stops answering. [Upstream firmware port](https://github.com/sidecartridge/md-drives-emulator/pull/45) · [EmuMD](https://github.com/neilrackett/emumd)

## Check TOS 1.00 startup with MIDI already arriving

The optional ACIA build adds a single keyboard and MIDI interrupt check before the Drives menu. It has its own application ID. Building it leaves the Signal 6 output alone. Build into a fresh directory with the usual SDK, assembler and linker options plus `--wifi --watchdog --signal --acia`. Use `symbols/BOOT.BIN` from that exact package as the guest for the Linux plugin.

On the 1.00 ROM with the original vector at $00FC281C, the shared interrupt line can already be low by the time TOS enables it. The clock query may then wait indefinitely for the keyboard controller. The pre-auto check requires the expected ROM, vector, MFP routing, input direction and edge polarity. Channel 6 must be enabled and unmasked, with the input low and neither a pending request nor a handler in service. With interrupts masked on the CPU it flips and restores only AER bit 4. TOS handles the pending bytes. Motorola describes the effect of an edge register write in [MC68901, Active Edge Register](https://www.tautec-electronics.de/Datenblaetter/Schaltkreise/MC68901.pdf#page=20).

With Unicorn installed, run `python -B sidecart/linux/check_acia_guard.py "$PACKAGE/symbols/BOOT.BIN"`. This executes the linked 68000 code over all combinations of the eleven conditions at three status register values. It verifies memory accesses and register preservation. The check models register values. Only the Hatari run can demonstrate an interrupt reaching TOS in the emulator.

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

Use `--cartridge-floppy` to put a read-only copy of the release disk at `/floppies/VSTUDIO.ST` on the emulated SD card and mount it as cartridge drive A. Hatari's own floppy drive stays empty. Use `--empty-floppy-slots` to enable the cartridge floppy driver with both slots empty and the release disk in Hatari's drive A. With neither option, cartridge floppy emulation is disabled.

Directory gestures use the cartridge accessory by default. Pass `--directory-mouse ikbd` to send those gestures through Hatari’s emulated keyboard and mouse controller. This mode reads the pointer position from GEM Remote while moving to each target. Both modes check the same file labels, selection highlights and TOS crash record.

Build with `build.py --trace-protocol` to record ROM3 parser timeouts and checksum errors. A timeout record gives the command, consumed bytes, declared size and elapsed microseconds between the last partial batch and the empty poll. These timestamps refer to the emulated firmware clock.

The Atari places command words in a DMA ring. A firmware thread can resume late while the remaining words are already queued. Both the Drives command loop and its setup terminal drain the available words before expiring a partial frame. An empty poll after 10 ms of inactivity abandons an incomplete command. The DMA ring carries no arrival timestamps, so a consumer suspended throughout a genuine bus interruption cannot measure the length of that interruption from the queued words alone.

From the repository root, run `python -m sidecart.linux.check_rom3_idle PATH/TO/symbols/rp.elf` with Unicorn and pyelftools installed. The check executes the package's linked DMA reader and decoder with a modeled transfer count and timer. It checks acknowledgements across a delayed queue drain and timer wrap, rejection after a genuine idle timeout, checksum rejection and recovery on the next complete frame.

Add `--ring` to follow consecutive file-close frames through the end of the DMA buffer and back to its start. The test reads the buffer size from the ELF and checks each frame's token and acknowledgement count. It exercises every split position with both halves queued in one poll and with the second half queued before a delayed poll.

Use `--capture video` to observe the framebuffer through Hatari. Use `--capture usb` to have the Atari write and send each 32,034-byte screenshot through the cartridge after Hatari shows that GEM has redrawn the labels. Use `--capture usb-immediate` to exercise requests during a redraw. Specify a fresh results directory for each run. Real-time operation is the default. `--fast-forward` accelerates Atari and firmware time relative to the Linux client's retry clock.

The run saves screenshots, hashes, guest acknowledgements and firmware counters in its results directory. On failure it also requests the 68000 registers and disassembly in `hatari.log`, the 108-byte TOS fault record in `fault.bin`, the display in `failure.png` and the retained drive-call history in `events.jsonl`. The debugger can retrieve the TOS fault record independently of the accessory. Keep GEMDOS tracing off when running this comparison. In the pinned Hatari fork it substitutes Hatari's cartridge header, which bypasses the Drives boot entry.

## Exercise both remote transports on one cartridge

Build the plugin with the additional option `--wifi-sdk "$PICO_SDK_PATH"` and GCC. The native build includes the Drives station code, its lwIP TCP callbacks, the pinned mbedTLS configuration and the USB dispatcher in the same process. EmuMD supplies a virtual CYW43 and a loopback TCP forward. The host supplies entropy through getrandom.

The directory comparison uses the bench's eleven-item `hd` root, its DESKTOP.INF and GEMCTL.ACC, a seed flash image from the emulator, and the C-1.png reference from the four-open comparison. The reference contains the directory status at (120,75) and the first four folder labels at (135,119). The optional Studio comparison uses the six-file A directory reference and the copy of VS Studio in the VSSTUDIO folder on C. Supply fresh output directories for separate runs.

```sh
python3 -m sidecart.linux.network_cycle \
  --hatari "$HATARI" --firmware "$DRIVES_BUILD" --bench "$ATARI_BENCH" \
  --tos "$TOS_ROM" --disk "$RELEASE/VSTUDIO.ST" --drive "$BENCH_DRIVE" \
  --seed "$EMULATOR_FLASH" --reference "$C_DIRECTORY_PNG" \
  --work "$RESULTS" --rounds 4 --studio-reference "$A_DIRECTORY_PNG"
```

The handover check disconnects a TLS client after the firmware stores a request. It recovers the guest acknowledgement over USB and again over a new TLS connection, and checks the firmware stored the command once. Each directory cycle alternates the transport opening C, checks the status text independently in Hatari, counts the firmware's Fsfirst and Fsnext calls, closes C with the other transport and reads the TOS crash record. The first cycle and every twentieth also fetch the same 32,034-byte Atari screen across both transports. Each cycle opens a new authenticated session. The runner copies the drive and creates a fresh key for that guest. RTC is enabled with an NTP destination on the virtual host.

Use `--seconds 28800` for eight hours of directory operations in one boot. With `--studio-reference`, `--studio-seconds 28800` keeps Studio open in a single relay session. USB queries Studio while the relay keeps the Wi-Fi connection alive between page changes. Use `--offline` in a separate run to boot with an unavailable access point, check that a TLS connection fails and open C over USB.

Add `--studio-midi` alongside `--studio-reference` to connect Hatari's two MIDI ports to the virtual VS-1680. The check clicks Play over USB, moves track 1 on the recorder, presses the Atari's 2 key and clicks Tracks over USB during playback. It retries one Wi-Fi fader trim over USB and clicks Stop over Wi-Fi. The results directory contains screenshots of the fader and page changes, both raw MIDI streams (`atari-midi-out.bin` and `recorder-midi-out.bin`), and the corresponding request IDs in `events.jsonl`.

With both `--studio-midi` and `--studio-seconds`, the recorder keeps playing for the dwell. Each USB state check records the new MIDI Clock pulses seen on the return wire. The run also checks for one MIDI Start and one final Stop around the full set of pulses.

Use `--wifi-only --studio-reference "$A_DIRECTORY_PNG"` for a cold boot with the emulated USB port disconnected. The client opens Studio from GEM over authenticated Wi-Fi, reconnects for each Arrange and Tracks command, then exits to GEM and checks its crash record. `--rounds` sets the number of Arrange and Tracks pairs.

Use `--menu-screen` for the TOS 1.00 File-menu regression. It opens File with one transport and requests a screenshot and status with the other while the menu is visible. It compares the captured menu pixels with Hatari video, dismisses the menu remotely, checks the TOS crash record and repeats with the transports reversed.

## GEM handoff after a lost reply

Use the Wi-Fi plugin with a private GEMDRIVE volume containing the remote accessory. Run once with each transport as the first caller.

```sh
python3 -B -m sidecart.linux.check_handoff --hatari "$HATARI" --tos "$TOS_ROM" \
  --bench "$ATARI_BENCH" --drive "$CARD_HD" --firmware "$PLUGIN_DIR" \
  --seed "$SEED" --work "$RESULTS/from-wifi"
python3 -B -m sidecart.linux.check_handoff --hatari "$HATARI" --tos "$TOS_ROM" \
  --bench "$ATARI_BENCH" --drive "$CARD_HD" --firmware "$PLUGIN_DIR" \
  --seed "$SEED" --work "$RESULTS/from-usb" --first-usb
```

The check lets the Atari move its pointer while leaving the acknowledgement uncollected. Only a fresh status query can take over once the answer is on the virtual SD card. The test then restores the pointer and requests the old answer over both links. It checks the original bytes, command count, ID conflict handling, pointer position and absence of a saved TOS fault.

## Delayed input on the other link

Run the full delivery check with a copy of the Studio disk and reference frames for the desktop and Tracks. Repeat with `--first-usb` in a separate work directory. This check replays a pointer move and a Studio trim after intervening traffic. It verifies pointer position and counts actual fader messages on Hatari's MIDI output.

```sh
python3 -B -m sidecart.linux.check_delivery --hatari "$HATARI" --tos "$TOS_ROM" \
  --bench "$ATARI_BENCH" --drive "$CARD_HD" --disk "$DISK" --firmware "$PLUGIN_DIR" \
  --seed "$SEED" --reference "$DESKTOP_PNG" --studio-reference "$TRACKS_PNG" \
  --work "$RESULTS/delivery"
python3 -B -m sidecart.linux.check_arm_delivery "$BUILD/symbols/rp.elf" "$MIXED_RUN/relay.jsonl"
```

The second check exercises the linked Cortex-M0 mailbox functions using a prior mixed relay trace. It models file I/O and SDK calls. Keep the trace private. It contains the original operator commands and replies.

## Selecting a relay before sending input

Run `python3 -B -m sidecart.linux.check_paired` with the arguments of `check_delivery` above and a fresh `--work` directory. This starts both relay processes for one private guest and uses the production GEM and Studio clients. It checks exclusive use of both relay directories, a paused relay, a missing directory, navigation between desktop and Studio, and a lost reply after GEM has received a move. It checks the final mouse position and counts distinct move IDs in both relay logs. The CLI decisions are in `selection.jsonl`.

For a silent Wi-Fi connection with USB absent, run `python3 -B -m sidecart.linux.check_paired_reconnect` with `--hatari`, `--tos`, `--disk`, `--bench`, `--drive`, `--firmware`, `--seed` and a fresh `--work`. This Linux test suspends just its private Hatari child including the emulated Pico. The ordinary Wi-Fi relay retires its pipes on a probe timeout. The log must show a new TLS connection followed by a single move ID and the Atari must acknowledge the requested position. A 68000-only pause lets the emulated Pico answer probes, so it exercises a different failure.

## Exit records and cartridge loading

Build the Signal application and use its `symbols/BOOT.BIN` for the Linux plugin's `--guest` argument. Use the same arguments as `check_delivery` above, including the three-file Studio folder and a fresh work directory for each command.

* `sidecart.linux.check_absolute --floppy` boots a private floppy without a cartridge and observes the test program exiting with code 23. Use `sidecart.linux.check_absolute` to load the same 38-byte program through GEMDRIVE, check the exit trap stack and check GEM for exceptions. Hatari's `--trace gemdos` occupies the cartridge slot, so the cartridge comparison uses a debugger breakpoint.
* `sidecart.linux.check_pexec --floppy` and `sidecart.linux.check_pexec` compare three load-only programs in GEMDOS. The first leaves a data segment in RAM. The next has no relocation table. The last requests a single relocation. The probe checks that the first two used the same TEXT address and that only the last operand gained its TEXT base. Pterm(23) indicates success. Pterm(84) identifies a relocated absolute operand. The cartridge run also saves `observation.json` from the emulator debugger. Run both tests with the same ROM. They require the m68k Linux GNU toolchain and mtools.
* `sidecart.linux.check_tos_exits` boots a private copy and runs two programs that deliberately raise exceptions in the emulator followed by a clean exit. It compares each retained record with an independent Hatari memory dump, including after 128 later drive calls. Never install this test volume on hardware.
* `sidecart.linux.check_accessory_pc` adds `--record FILE --launch-id ID --crash-id ID` from a private incident. It accepts a TOS user-mode illegal-instruction record, matches the live GEMCTL code in the guest and compares the debugger's 15 general registers, USP, SR and PC with the saved record. `--idle-polls N` waits for additional desktop polls before the last request. `--bus-error` substitutes a guest-only bus fault for a normal Studio exit. Any register difference fails the comparison and is saved in `comparison.json`. A match establishes the guest execution path. The record does not include the instruction bytes fetched by the physical CPU.

The [Atari Compendium, GEMDOS Processes](https://frummel.org/~weedz/atari/docs/The_Atari_Compendium.pdf#page=31) documents the ABSFLAG word at offset 26. Programs that set it can end without a relocation table. The pinned Studio and Remote binaries have this flag clear. A corrected absolute loader does not explain their crashes.

To check a guest-only reset, use the two-link setup with no real MIDI device attached. Both inboxes have a request outstanding at reset. The test requires the new desktop to acknowledge fresh input and both links to refuse the old request IDs.

```sh
python3 -B -m sidecart.linux.check_reset --hatari "$HATARI" --tos "$TOS_ROM" \
  --bench "$ATARI_BENCH" --drive "$CARD_HD" --disk "$DISK" --firmware "$PLUGIN_DIR" \
  --seed "$SEED" --work "$RESULTS/reset"
python3 -B -m sidecart.linux.check_arm_exits "$BUILD/symbols/rp.elf" \
  "$MIXED_RUN/relay.jsonl" "$EXIT_RUN/usb-after.jsonl"
```

The second test replays the two measured exit records in the linked Cortex-M0 firmware, including duplicate suppression and retention after eight changes. The bridge harness models SD operations and the SDK memory and divider routines. It checks the real diagnostic encoder, mailboxes and reset handler.

## Signal diagnostic

Include `--signal` with `--watchdog --wifi-sdk "$PICO_SDK_PATH"` when building the EmuMD plugin. Use an unused work directory for each run and a disposable seed flash. The driver options below set a simulated radio level. The USB path runs through a pseudo-terminal, the production relay and the normal command-line client.

```sh
python3 -B -m sidecart.linux.check_signal --hatari "$HATARI" --tos "$TOS_ROM" \
  --bench "$ATARI_BENCH" --drive "$CARD_HD" --firmware "$PLUGIN_DIR" \
  --seed "$SEED" --work "$NEW_RUN" --rssi -75 --quality "Very weak"
python3 -B -m unittest sidecart.test_signal
```

Replace the final two options with `--rssi -85 --quality Unusable`, `--rssi 0` or `--offline` for the other cases. The test checks the expected value or null response, request count, GEM status before and after sampling, and the TOS exception record. Online runs also check an outstanding GEM command and the five-second cooldown.

For the linked ARM binary, use an environment with Unicorn and pyelftools and run `python3 -B -m sidecart.linux.check_arm_signal "$SIGNAL_BUILD/symbols/rp.elf"`. Optional `--samples` accepts a JSONL file with one observed `rssi_dbm` and `label` pair per line. This exercises the compiled quality labels and offline responses. Neither test measures physical CYW43 signal strength or radio read latency.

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

The host defaults are six seconds without relay or Pico activity and 45 seconds without a poll from the expected guest. The Pico watchdog build records missing relay heartbeats after 30 seconds and missing guest polls after 45 seconds, once that source has been seen. These are observations. Only a failure of the firmware runtime loop to feed the device timer for eight seconds requests a device reset. After a recorded expiry or hard fault, the device can retain its timer enable bit. The diagnostic build disables the owned timer on entry to main, before SD or Atari drive setup. It reports the hardware enable bit as `timer_enabled`, alongside `armed` and the saved state through `{"diag":3}`. Its retained words are volatile across loss of power. The Cortex-M0 handler captures the stacked PC and LR when the stack frame lies inside SRAM. An invalid frame leaves both values zero. The hook is installed for core 0 when its vector table is writable.

Use `sidecart/build_firmware.py --watchdog` with the usual pinned SDK configuration to cross-build the opt-in RP2040 package. The output includes the ELF, linker map and raw binary under `symbols/`. Keep those files with the corresponding UF2 hash for address lookup. The separate USB and Wi-Fi variants have distinct application IDs. The following offline check executes the linked fault handler with main, process, boundary and invalid stacks. It requires Unicorn and pyelftools.

```sh
python3 sidecart/linux/check_arm_fault.py "$FIRMWARE_PACKAGE/symbols"
```

## Test the hardware timer on a detached Pico

The standalone USB fixture links Drives' real `runtime_health.c` and the Pico SDK watchdog driver. Run it on a Pico powered only by Linux USB, with the Atari disconnected and the SD card out. The separate Drives packages arm their watchdog after drive initialization. The fixture arms it directly.

Build with the same SDK revision and ARM compiler used for Drives. Set `PICO_SDK_PATH` and put the ARM toolchain on PATH.

```sh
cmake -S sidecart/bench_watchdog -B "$BUILD" -DPICO_BOARD=pico_w -DPICO_NO_PICOTOOL=1 -DCMAKE_BUILD_TYPE=Release
cmake --build "$BUILD" --parallel 4
arm-none-eabi-objcopy -O binary "$BUILD/watchdog_bench.elf" "$BUILD/watchdog.bin"
```

For the physical gate, save the full BOOTSEL flash to a private file with `picotool save -a -v`, pin the identified USB port and flash ID, and compare the backup with the device before writing. On this RP2040 the diagnostic write covered the first 36,864 bytes of flash. The last 4 KiB sector was padded with its original bytes. With the USB fixture running, execute the gate below. `$USB_SYSFS_DEVICE` is the physical USB port directory and `$FLASH_ID_HEX` is the ID from `picotool info -d`, without the 0x prefix.

```sh
python3 sidecart/bench_watchdog/check.py "$USB_SYSFS_DEVICE" "$FLASH_ID_HEX"
```

The gate reads firmware and hardware status, then sends one tagged request to stop feeding the timer. It requires a change in USB address, the SDK reset cause, matching retained command and feed time, and a cleared hardware enable bit. The fixture inserts an 8.5-second delay before USB initialization on the recovery boot. The host checks that the same boot progresses through another eight seconds. A trial should end by returning the fixture to BOOTSEL, restoring all changed sectors from the original image and comparing a fresh full-chip read with the original backup. Keep the read-backs private.

The first isolated run detected the timer still enabled after a reset, even though the software flag said it was disarmed. The corrected run captured the retained values, saw the hardware timer disabled, and compared all 2,097,152 restored flash bytes. The test evaluates the watchdog on the detached RP2040. The Atari-side desktop crash requires a separate comparison.

## Compare normal and faulting child exits

Use the ordinary desktop comparison arguments with `--rounds 1 --child-exit normal` or `--rounds 1 --child-exit illegal` and a new work directory. The runner copies the supplied release disk and replaces the Studio icon's program on the copy with a minimal 68000 child. GEM opens and selects files normally, then launches the child by mouse. The runner drains the Pico dispatch history from before the double-click until at least five seconds after the first recorded termination, then reads the TOS crash record. A gap in the history makes the comparison inconclusive. The resulting JSON records the number and maximum consecutive run of GEMDRIVE Pterm dispatches. In the diagnostic build, each drive-history page also reports `pterm_owners`. Each pair contains the offset into that page's `calls` array and the process basepage address supplied by the Atari. This field travels in the normal relay log and requires no disk access during the call. The illegal-child gate compares the address immediately after the 256-byte basepage with the real fault PC.

## Recover a TOS crash record before GEM starts

Build a new writable diagnostic image from a release floppy with no AUTO folder. Its sole AUTO application, CRSAVE, copies TOS 1.x's 108-byte record at $380 in supervisor mode before opening any files. A clean cold boot leaves the disk alone. On a boot with a valid record, CRSAVE writes the next available CRASH000.BIN through CRASH999.BIN on A:. It closes and reads the temporary file back before renaming and checking the final copy. Rerunning it with the same record preserves the existing file. A partial write is kept for inspection. A warm reset may preserve the record long enough to archive it. The observed exception can predate the incident under investigation.

```sh
python3 -m diagnostics.build_crsave "$RELEASE/VSTUDIO.ST" "$NEW_IMAGE"
python3 -m diagnostics.check_crsave "$HATARI" "$TOS_ROM" "$NEW_IMAGE" "$NEW_RESULTS" --fault bus
```

Use separate result directories for `--fault address` and `--fault illegal`. The test adds a second AUTO program to a private copy of the image, takes a debugger snapshot of the TOS record, warm-resets twice, and compares the saved file with all 108 original bytes. Use `--prior-record` with an archived record from a different exception to check that both an earlier crash and an interrupted write survive a new crash. The image produced by the builder contains only the recovery utility in AUTO.

## TOS startup and process ownership

Build the separate TOS 1.00 image by adding `--wifi --watchdog --signal --tos100` to the usual firmware build. Use a fresh output directory. Feed that build's `symbols/BOOT.BIN` to the Linux plugin builder. The build combines the serial interrupt check, a temporary AES startup stack and a check of memory ownership when GEMDRIVE runs a child. It leaves Signal 6 available for comparison.

For the smallest exit test, use an EmuMD build of Hatari, the Drives source tree with its plugin already built, an ST ROM and an emulator flash seed. Give each run its own new work directory.

```sh
python3 -B -m sidecart.linux.check_auto_exit --hatari "$HATARI" --tos "$TOS_ROM" \
    --upstream "$DRIVES" --seed "$FLASH_SEED" --work "$NEW_RUN"
```

The test creates a private AUTO folder with one program. Its entire eight-byte text segment calls Pterm(0). A debugger breakpoint checks that the CPU entered this program with no saved exception. The test saves the final RAM image at VBL 9000 and fails on a new exception. On the December 16 bench, stock Drives v1.2.2 on TOS 1.00 reached $A704, then saved exception 4 at $A578. The ownership patch reached the same entry and left the record clear. Both TOS 1.04 runs reached $B256 and left the record clear. The real VSCONTROL comparison had an empty AUTO folder.

For startup tests, `check_aes_startup` consumes completed emulator capture directories containing `events.jsonl`, `ram.bin` and `hatari.log`. It checks continuing GEM polls, ST Medium, the TOS record, the reserved stack boundaries and the actual Super argument. With Unicorn and the linked BOOT.BIN, `check_aes_entry` replays the captured Super frame and `check_owner_guard` exercises the two memory descriptors. Each requires the matching private TOS ROM and a RAM image from its own breakpoint.

## Inspect a stale folder heading on the bench ROM

The optional GEMVIEW build in the Atari tools checkout at `e57ce5d`
adds `frame`, `region` and a guarded `repaint`. See its
`docs/gemview.md` for the supported geometry and operator steps.
Use a new private copy of the boot drive with one active accessory.
The following commands build an accessory for that copy. The loader
requires the exact recorded binary. It leaves the ordinary `--accessory`
and Studio builds separate.

```sh
bash "$BENCH/atari/build.sh" "$OUT" gemview
python3 -B -m diagnostics.build_checked_upper --gemview \
  "$OUT/GEMVIEW.ACC" "$HD/GEMCTL.ACC"
```

For an isolated replay use a fresh 1 MiB TOS 1.00 guest, a private
flash seed, a matching Drives plugin directory and the measured desktop.
The incident log contains the 21 distinct USB and Wi-Fi batches in their
original order. The root reference is a native ST Medium capture.
The stock run uses the original checked upper accessory, and supplies
the folder reference for the remaining tests. Use a new directory for
every result.

```bash
base=(--hatari "$HATARI" --tos "$TOS_ROM" --firmware "$DRIVES_BUILD"
      --seed "$FLASH_SEED" --disk "$DISK" --bench "$BENCH"
      --root-reference "$ROOT_PNG")
python3 -B -m sidecart.linux.check_redraw "${base[@]}" \
  --drive "$STOCK_HD" --incident "$INCIDENT" --case stock --work "$REF"
python3 -B -m sidecart.linux.check_redraw "${base[@]}" \
  --drive "$HD" --incident "$INCIDENT" --case freeze --reference "$REF" --work "$REPLAY"
for cause in freeze clip area
do
  python3 -B -m sidecart.linux.check_regions "${base[@]}" \
    --drive "$HD" --case "$cause" --folder-reference "$REF/folder.png" \
    --work "$RESULTS/$cause" || exit 1
done
```

**VERIFIED in Hatari, 16 December 2026.** Both Signal 6 and Idle 1
returned the same heading and icons on all three forced stale displays.
The six region checks exited 0. Each compared readouts with separate
debugger snapshots and required refusals from both the Linux client and
the guest for missing, unexpected or linked rectangles, changed flags,
clipped geometry and an unrecognized freeze value. A Wi-Fi redraw for
the isolated freeze in the mixed-link replay produced the stock image
byte for byte on both builds. The actual Studio program then launched
and switched pages in the separate paired `stlink` checks.

## Status reads in TOS 1.00

For an isolated Word 1 build, pass `--wifi --watchdog --signal --trap-check --tos100 --bank-screen --idle-guard --open-args --word-status` to sidecart/build_firmware.py. Give sidecart/linux/build.py the matching BOOT.BIN via `--guest`, the Pico SDK via `--wifi-sdk`, and `--watchdog --signal --trap-check`. Check the embedded Atari image with `python3 -m sidecart.linux.check_firmware_pair` before comparing runs. Word 1 loads the complete status word and tests bit 13 in a register. The earlier byte test remains available by omitting `--word-status`.

Run the following modules with `python3 -m sidecart.linux.MODULE --help` for the required private Hatari inputs.

* `check_status_words` checks both reads independently, including bits 13, 14 and 15, the filename, the selected handler and the reply over both links.
* `check_saved_mode` tests a changed supervisor bit through GEMDOS dispatch.
* `check_line_f` compares a saved physical report with the TOS record and cartridge history after an instruction change in the emulator. Keep the unmodified run as a control.

## Gaps / not covered

The observed heading on the physical Atari alone cannot distinguish
these cases. No new diagnostic accessory was installed for this test.
The replay keeps batch contents and order. It changes the spacing and
omits the host's screen transfer requests. Low-level RAM changes are
controlled inputs to Hatari.

Linux models the cartridge address space, firmware loop and file operations. RP2040 pin timing, cartridge contacts, the physical floppy mechanism, USB electrical behavior and intermittent Atari RAM faults require bench measurements. The native port uses the host filesystem for the SD card. A desktop pass establishes behavior for the named ROM, media, capture mode and run length. The physical four-bomb crash still needs a fault record from that occurrence.

The EmuMD port executes firmware C on the host and models timer expiry. The Cortex-M0 instruction test exercises the linked fault handler separately. Retention through the normal Booster and Drives boot sequence, physical hard-fault handling, loss of host power, and recovery on a damaged physical floppy require separate tests. A CPU that stops before entering an exception handler can leave no fresh TOS record.
