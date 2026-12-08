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

## Gaps / not covered

Linux models the cartridge address space, firmware loop and file operations. RP2040 pin timing, cartridge contacts, the physical floppy mechanism, USB electrical behavior and intermittent Atari RAM faults require bench measurements. The native port uses the host filesystem for the SD card. A desktop pass establishes behavior for the named ROM, media, capture mode and run length. The physical four-bomb crash still needs a fault record from that occurrence.
