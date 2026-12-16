# Live Studio control

The [1040ST bench status](../diagnostics/BENCH-STATUS.md) records the physical launch and directory failures, the comparison runs, and the next hardware test.

The private control disk boots from the emulated A: drive. For local mouse, keyboard and MIDI, load VSTUDIO.PRG in ST Medium. Session (4) shows the reported MIDI model, the replying device ID and the measured identity round trip in milliseconds. Identify broadcasts another inquiry. Studio measures from sending the inquiry to parsing the complete reply using the Atari's 200 Hz clock.

For Linux control, the separate Pico W firmware adds a USB serial port during emulation. Enable GEMDRIVE on the letter used to build the disk. Its setup menu continues to offer USB mass storage. The emulator writes its own mailbox in the VSCTRL subdirectory of the chosen GEMDRIVE root. Codex, Claude Code and a shell use the same local client. Run these commands from the repository root. Use Python 3. Open the cartridge tty directly or use a Studio endpoint shared by its operator. PNG export also uses Pillow.

```sh
python3 build_studio.py --sidecart-control C
python3 sidecart/control.py --tty /dev/ttyACM0 info
python3 sidecart/control.py --tty /dev/ttyACM0 page session
python3 sidecart/control.py --tty /dev/ttyACM0 screen /tmp/studio.png
```

For Claude Code or another client with a private device namespace, start the relay once in the host terminal. Give it a new directory under your home or workspace. Only the operator can open its two pipes. The relay holds the serial port while running and validates Studio's protocol before forwarding requests.

```sh
python3 sidecart/relay.py --tty /dev/ttyACM0 --directory "$HOME/vs-studio-link"
```

If the operator needs elevated access to open the tty on ai-lab, launch that same relay with `sudo -n /usr/bin/python3`. It drops back to the invoking user before creating the endpoint. Either agent can then use the following commands in its normal shell.

```sh
python3 sidecart/control.py --link "$HOME/vs-studio-link" info
python3 sidecart/control.py --link "$HOME/vs-studio-link" screen /tmp/studio.png
```

When both relays serve **the same cartridge**, Codex, Claude Code and the operator can use the same two directories. Set `ATARI_BENCH` to the local atari-1040st checkout. Use the first command at the GEM desktop and the second with Studio open.

```sh
python3 sidecart/gem_control.py --links "$HOME/vs-studio-link" "$HOME/vs-wifi-link" --bench "$ATARI_BENCH" status
python3 sidecart/control.py --links "$HOME/vs-studio-link" "$HOME/vs-wifi-link" state
```

The first directory is preferred. Reverse them to prefer Wi-Fi. The client reserves both available endpoints for the command and stops if another operator holds either lock. It asks the Pico for a fresh poll count before sending input. A missing or unresponsive preferred relay lets the client try the second one during this check. The counter shows the link can reach the Pico. Only a reply from GEM or Studio confirms the Atari responded. The client writes its selection to standard error and leaves the JSON reply on standard output.

If both relay folders are absent the command fails immediately. When a relay is attached but silent, the client tries the other link after a 1.5 second probe. If neither has replied yet, the total selection window is ten seconds. This allows a Wi-Fi relay to replace its pipes during its first reconnect. Only read-only probes can cross that reconnect. The client rechecks ownership and takes a new lock on any replacement pipes before using them.

If a reply goes missing after input starts, inspect the screen or ask for fresh status before acting again. The client keeps that action on the selected relay. Repeating a command in a new process creates a new request and can repeat an action. Use a single USB `--link` or `--tty` for `signal`.

Open the PNG in the agent's image viewer. It contains the current 640 × 200 Studio framebuffer, with the origin at the upper left. Use coordinates in the original image even if the terminal scales the preview. Capture again after an action to see updated labels, values, highlights, waveforms and prompts.

| Command after `--tty DEVICE` or `--link DIRECTORY` | Studio action |
| --- | --- |
| `wait-ready` | After launching Studio from GEM, wait for two fresh Studio mailbox opens, then read the current page. Requires cartridge firmware with mailbox poll counters and a current relay when using `--link`. The default total deadline is 15 seconds. |
| `info` | Read the selected page, mixer desk and strip, sequencer bank and track, prompt, local play and record-request flags, audio wait flag and current footer. |
| `page NAME` | Select tracks, arrange, editor, session, takes, audio or joystick. |
| `desk NAME` | Select tracks-1-8, tracks-9-16, inputs, eq-aux, effects or routing. Selecting inputs again toggles its bank, as on the Atari. |
| `transport NAME` | Use zero, rewind, forward, play, stop, record or punch-out. Record opens Studio's confirmation. |
| `click X Y` | Press and release the left mouse button on the visible control or grid cell. |
| `drag X Y END_X END_Y` | Press at the first coordinate, drag the mixer fader or pan to the second coordinate and release. |
| `hold X Y`, `move X Y`, `release X Y` | Send intermediate points of a fader or pan gesture. A physical input can take over, and an idle remote drag releases after five seconds. |
| `key CHARACTER` | Type a character or send enter, backspace, escape, space, delete, F1–F10 or Shift+F1–F6 (use lowercase names such as `shift-f1`). Studio interprets it in the current page or text field. |
| `joy INPUT ...` | Press up, down, left, right or fire using the saved joystick map. Multiple inputs form a chord. Fire is also the right mouse button. |
| `confirm yes\|no PROMPT` | Answer the named prompt only if that same confirmation is open. For example, `confirm no record`. |
| `screen PATH.png` | Save an application screenshot. Each block belongs to one capture. |
| `state`, `tracks`, `arrange` | Original three commands for either USB firmware generation. |

For example, open Takes, capture the screen, click a track and V-Track intersection, then inspect the highlighted candidate before using Apply. The same click command reaches the Arrange cells, Editor notes, EQ and sends, effect algorithm parameters, recording-bus routes, audio edit tools, locator slots, and joystick assignments. Audio names and marker positions use the same keystrokes as the physical keyboard.

The JSON result acknowledges application input. Recorder responses appear in the footer, returned controls and meters. An Audio panel click can return `busy` while Studio is waiting for a Roland reply. Read `info` until `audio_waiting` clears before pressing again. Exit status 0 indicates a guest acknowledgement, 2 a declined input and 1 a failed exchange. If a request times out, inspect the screen and state before repeating an edit. The client retries one logical action with a single request ID.

## Start GEM in ST Medium

On the SC1224, select **Options → Set Preferences → Medium → OK**. When GEM returns with the narrower text, choose **Options → Save Desktop**. Use the same boot drive on subsequent starts. With the bench's GEMDRIVE C mapped to `/hd`, the root preference file is `/hd/DESKTOP.INF`. A Studio program launched from a subfolder still uses the root desktop preference at boot.

In a TOS 1.00 Hatari cold-start comparison with an empty A and a mounted C, the guest resolution byte at `$44C` read 0 without a saved desktop and 1 with the tested Medium desktop. The tested file's preferences line begins `#E 1B 02`. The second value selects Medium. When editing an existing layout, preserve its other preferences and entries. [Atari 1040ST owner's manual](https://manuals.plus/m/5a3cf0624c2c7797670c655a0f6d53399a78853f77580a4b71f451c155c8afa7) · [DESKTOP.INF format](https://www.atarimania.com/mags/pdf/compute-atari-st-issue-04.pdf#page=40)

### Launch Studio when Drives boots

On the physical 1040ST, the December 6 test reached the GEM desktop with the launcher renamed to `C:\AUTO\STARTGEM.OFF`. Starting the same Studio build (`87d32c1`) by hand from `C:\VSSTUDIO` displayed live fader levels and then dropped back to GEM with two bombs. Leave the launcher disabled on this bench while diagnosing the manual-launch fault.

The same PRG and RSC on virtual A: produced three bombs. The crash reader showed exception `$03`, saved PC `$000149FA`, and access address `$00014A05`. A subsequent physical load check of that disk passed for the file and for the relocated TEXT and DATA segments. To repeat the check, run `python3 diagnostics/build_loadcheck.py VSCHECK.ST LOADCHK.TOS` from the repository root and open the resulting checker in GEM with the tested image mounted as A:. The checker loads Studio as a child and stops before its first instruction. The displayed TEXT base belongs to that diagnostic load.

With the control build and its RSC in `C:\VSSTUDIO`, a TOS 1.00 setup can use STARTGEM in `C:\AUTO`. Put the path `C:\VSSTUDIO\VSTUDIO.PRG` on the first line of `C:\STARTGEM.INF` with a CRLF line ending. The boot C volume must also contain the Medium desktop settings. Choose **Drives + Studio Controls** in Booster. Any Drives profile booting the same C volume also runs that AUTO folder. To restore the ordinary desktop startup, rename `C:\AUTO\STARTGEM.PRG` to `STARTGEM.OFF`.

Bring your own STARTGEM program. The TOS 1.00 emulator test used a 974-byte copy with SHA-256 `f25a81fca2e55e316b0a6c3759a991348caae7ca18caf9b877508d10b433b182`.

## Firmware and emulation

```sh
python3 sidecart/build_firmware.py --output /path/to/new/output
python3 test_studio_hatari.py --disk VSCTRL.ST --rom /path/to/tos.img --identity
python3 test_studio_hatari.py --disk VSCTRL.ST --rom /path/to/tos.img --sidecart-control
python3 test_virtual_vs.py --disk VSCTRL.ST --rom /path/to/tos.img --sync Clock
```

The firmware builder uses the pinned Drives Emulator v1.2.0 tag, vasm, vlink, the Arm bare-metal toolchain, CMake and Pico SDK dependencies. It accepts the existing PICO_SDK_PATH, PICO_EXTRAS_PATH and FATFS_SDK_PATH when their revisions match the upstream submodules. PICOTOOL_OVERRIDE_DIR can point to an installed picotool. The output contains a Booster manifest and UF2 with a separate app UUID. The builder checks every UF2 block against the linked binary and application flash range.

The running desktop client sends a canonical JSON line containing a random request ID. The Pico validates the complete line, publishes the request through FatFs and returns a reply with the matching ID. The Atari polls every 50 guest ticks, skips pre-launch requests and services normal input between polls. A repeated USB request reuses the same ID. In firmware, an idle request-file open returns immediately before accessing the card. The physical MIDI ports operate independently of the USB polling interval.

To operate the virtual pair interactively, launch it with a new bench directory:

```sh
/usr/bin/python3 virtual_vs.py --disk VSCTRL.ST --rom /path/to/tos.img --run-dir /tmp/my-vs-bench --sidecart-control
```

Once GEM opens, launch VSTUDIO.PRG from the emulated A drive. Pass `--link /tmp/my-vs-bench/studio.link` to the same client. Each bench has its own writable disk copy, virtual recorder and mailbox. To run the paired workflows over this path, add `--sidecart-control` to `test_virtual_vs.py`.

The Hatari control gate runs the same C request dispatcher with a POSIX serial and filesystem adapter. It boots the Atari program, checks the rendered pages, sends local input, exercises prompt handling, monitors virtual VS-1680 MIDI traffic and measures Linux-injected Play and Stop keys to virtual recorder dispatch.

For a standalone installation, copy the matching UF2 and JSON files to the microSD card's `/apps` directory and select the new app in Booster. Keep the stock Drives Emulator installed to return to its original settings. Use a separate `.ST.RW` disk image when saving Atari sessions on the emulated floppy. [SidecarTridge firmware packaging](https://docs.sidecartridge.com/sidecartridge-multidevice/programming/)

On the physical bench, Booster listed the separate app and the SC1224 displayed its `v1.2.0-vsctl1` setup screen. Its first setup used GEMDRIVE C: and an empty drive A. Press Space during the countdown, press A to select the control image, then press E to reach GEM. Connect the Pico USB cable to Linux and open the control build of VS Studio.

The expanded firmware identifies as `Drives + Studio Controls`, version `v1.2.0-vsctl2`. Use its matching PRG. It has a separate Booster UUID from the first USB build. On this bench, boot Booster with Pico USB disconnected and reconnect USB once Drives is running.

Linux bound `cdc_acm` to `cafe:4001`. At the GEM desktop the physical cartridge returned a matching `expired` reply to `state`. The client's default six-second timeout allows that reply to arrive after the five-second guest deadline.

The 1040ST also ran the control build from `C:\VSSTUDIO\VSTUDIO.PRG` with `VSTUDIO.RSC` alongside it and GEMDRIVE C: mapped to `/hd`. In ST Medium, ai-lab sent `state`, `arrange`, `tracks` and `state` through `/dev/ttyACM0`. All four client invocations exited 0. Studio reported Tracks, Arrange, Tracks and Tracks, with strip 1, bank 1 and track 1 throughout. Marc confirmed the change on the Atari and the camera showed the Tracks mixer afterward. The bench used `sudo -n` to open the serial device.

### Cable-free GEM and Studio control

Build the separate Pico W app with the same toolchain and `python3 sidecart/build_firmware.py --wifi --check-wifi-tls --output BUILD-DIRECTORY`. The app identifies itself as **Drives + GEM Wi-Fi**. It uses station mode and listens on the Pico's assigned IPv4 address, port 41680. GEM needs the remote accessory on its actual boot drive. Studio needs its C: control directory. Both use the existing commands.

The USB and Wi-Fi packages reserve the RAM-backed cartridge ROM at link time. The package builder checks the heap limit for both transports. To exercise the linked allocator in Unicorn, run `python3 sidecart/linux/check_arm_runtime.py PACKAGE/symbols/rp.elf heap` on a watchdog build. The `station` check on the Wi-Fi build injects one radio initialization error and checks the 30-second retry across a timer wrap. A valid provisioned key remains available during this retry.

On a freshly formatted control card, copy the Wi-Fi build's matching `<uuid>.json` and `<uuid>.uf2` into `/apps` using the local reader. Include both in the card read-back alongside `/hd/GEMCTL.ACC` and the Studio files. Booster reads its app list from the inserted card, so check that the Wi-Fi app is listed and boots while the card is still keyless.

The firmware reads a 32-byte pre-shared key as 64 hex digits in `/VSNET.KEY` on the card. Its virtual hard drive must map to a subdirectory such as `/hd`. The stock File Manager serves the entire card without authentication.

With one card, power down the Atari, disconnect Pico USB and put the existing card in a trusted local reader. Keep its files and filesystem intact. The operator supplies `VSNET.KEY` at the card root and the matching key to the Linux relay. Eject the card cleanly, return it to the unpowered cartridge and boot the selected Drives app with SELECT released. Leave Pico USB disconnected through setup, which supports USB mass storage. Before using Booster or File Manager again, remove the key file from the card using the trusted reader and keep the matching secret on the host. If using separate cards, switch to the keyless maintenance card instead. Power down before each card change.

On Linux, the operator supplies the matching key through `VS_STUDIO_WIFI_PSK` in the relay's environment. Use Python 3.13 or newer with OpenSSL PSK support. Set `PICO_HOST` to the Pico's station address. The relay opens one outbound connection and gives both agents a local FIFO directory.

```sh
python3 sidecart/relay.py --wifi "$PICO_HOST" --directory "$HOME/vs-wifi-link" --pico-stats
```

From a separate terminal, either agent can run these commands.

```sh
python3 sidecart/gem_control.py --bench "$ATARI_BENCH" --link "$HOME/vs-wifi-link" status
python3 sidecart/control.py --link "$HOME/vs-wifi-link" info
```

Run the first command with GEM active and the second with Studio active. The relay authenticates to the Pico and exposes its pipes to the operator. Clients using the pipes need no key. A direct client can also use `--wifi` when the relay is closed.

#### When Wi-Fi goes quiet

After three seconds without a matching reply the Linux relay asks the Pico for its own status. This lets GEM take longer if the cartridge is answering. A status probe that goes unanswered for five seconds retires that connection. Keepalive probes also have a five-second deadline. Retries of a client request cannot keep moving that deadline.

On a timeout, reset or aborted connection the relay removes the old pipes and discards queued output. An interrupted client must check the resulting screen or recorder state before deciding what to do. **A missing reply leaves the outcome unknown.** The relay never transfers a command to the replacement connection. An explicit peer close ends the relay.

After losing an established link, the relay waits 1, 5, 25 and 95 seconds between connection attempts, stopping at the first success. This allows time for the Pico's 120-second client slot to expire. Each attempt has a 12-second deadline. An authentication error ends recovery. New pipes appear only after a successful handshake. Look for `wifi_probe`, `wifi_lost`, `wifi_retry` and `wifi_reconnected` in the relay log. Confirm with a new status request. The USB relay stays independent.

Run `python3 -B -m unittest sidecart.test_wifi_recovery sidecart.test_wifi_relay sidecart.test_wifi sidecart.test_diagnostics` for loopback and FIFO checks. These checks cannot measure radio coverage or establish whether a physical action took place during a lost connection.

For the emulator check, run `python3 -m sidecart.wifi_hatari_gate --relay --pico-mbedtls "$PICO_SDK_PATH/lib/mbedtls" --rom "$TOS100" --bench "$ATARI_BENCH" --accessory "$GEMCTL_ACC"`. It compiles the firmware TLS code and command dispatcher for the host and runs GEM and Studio in Hatari. The TOS 1.00 run compared both screens with the guest framebuffers, switched Studio to Arrange and returned to GEM over one authenticated session. The TLS test also rejected an incorrect key and client identity.

The Wi-Fi build used 630,008 of 1,048,576 application flash bytes. Its linker map showed 38,128 bytes between the heap start and cartridge ROM. In the linked Cortex-M0 handshake and diagnostic-reply test, the smallest observed free block available for a single allocation in the 10,240-byte TLS arena was 4,960 bytes.

#### If a GEM answer goes missing

After a dropped connection, ask for GEM status on the other link. In the handoff build, if the Atari has already committed the first answer, the Pico can retain it and accept one fresh status request. It still returns `in-use` for clicks, keys, mixed batches or a request that GEM has not finished. A second uncollected answer cannot displace the first during the 22-second client retry window.

The retained reply is tied to the original request ID and exact batch bytes. A late retry can read that reply without writing the command again. Screen and keyboard-table files still belong to the most recent active request. Confirm the actual desktop before issuing any new input. The cartridge keeps this state in RAM and loses it on reset.

Studio also accepts a fresh status or information query once the Atari has closed the matching reply. The Pico retains one uncollected Studio reply for at least 31 seconds. A new input cannot take over a pending request.

Each mailbox remembers the IDs of the last 128 superseded inputs across both links. Read-only status and screen queries do not use up that history. A delayed copy of an input whose answer is no longer available returns `retired` without writing the input again. Check the current state before deciding whether to issue a new action. An ID older than the history or a Pico restart falls outside this protection.

#### Check reception while keeping GEM open

The optional **Drives + GEM Signal** application (`v1.2.0-signal6`) includes the GEM and Studio handoff changes and has its own Booster entry. Use the normal Pico W build command with `--wifi --watchdog --signal` and a fresh output directory. Omit `--signal` to build the regular image. Building the package leaves the cartridge untouched.

#### Recover an earlier TOS exception

With the Signal image, a process exit through GEMDRIVE can preserve a 108-byte TOS record even if the desktop later stops responding. The Atari samples the fixed low-memory record at `$380` in its existing Pterm call. The Pico retains the last eight changes in RAM. A repeated observation of identical bytes adds no duplicate. Use a relay with `--pico-stats` to collect the drive trace. To read a completed log and save the original bytes in a new private directory, run

```sh
python3 -IB sidecart/tos_records.py "$LOG" --save "$NEW_DIRECTORY"
```

Each `tos` page identifies the drive sequence, the owner observed at exit and the Pico uptime. The owner is the process exiting when the bytes were observed. An earlier TOS fault can persist at that address. The receipt time belongs to the relay. A jump in the record number can indicate that earlier snapshots were overwritten. Keep the log and raw bytes private.

The record needs a valid TOS signature and a Pterm dispatch. A hard freeze before Pterm may leave no record. Resetting the Pico loses its RAM history. Resetting the Atari alone leaves the powered Pico's history intact. The diagnostic driver also honors the ABSFLAG field on absolute executables, skipping relocation when that field is nonzero.

When GEMDRIVE receives the Atari's reset command, the Pico cancels both pending inputs, invalidates held replies and closes access to the old screen and keyboard captures. The last files remain on the SD card. A reply of `retired` means the command can no longer be collected or run with that ID. Its effects before reset may still need checking on the recorder. Use a fresh status request before continuing.

With the diagnostic application running, use the matching **USB** relay. Pause recording, disk operations and remote input first. The radio driver reads signal strength synchronously, so the request can delay cartridge work. The relay and watchdog never schedule measurements.

```sh
python3 -B sidecart/gem_control.py --link "$HOME/vs-studio-link" signal
```

The command makes one request. A successful response has `source=pico`, a negative `rssi_dbm`, the Drives quality label, the Pico uptime in `ms` and the time spent reading the radio in `sample_ms`. A reading closer to zero means stronger reception. Compare several readings before and after changing access point placement. Check for relay reconnects separately. A momentary signal value cannot identify the cause of a disconnect or a TOS fault.

* Exit 0 means a reading was returned. Hatari labels its simulated input `source=emumd`.
* Exit 2 with a JSON reply means no reading. `busy` indicates active command traffic, `cooldown` gives the remaining `retry_ms` of the five-second interval, `offline` indicates no usable station connection and `unavailable` indicates no valid driver reading. Both measurement fields are null.
* A missing reply exits 1. Check the firmware and USB relay versions. Direct Wi-Fi and Wi-Fi relay requests are rejected locally. GEM does not have to answer for the USB radio check to work.

See [the emulator checks](linux/README.md#signal-diagnostic) before any test on physical hardware.

## GEM desktop control

The USB firmware builder produces **Drives + GEM Remote**, version `v1.2.0-gemlog4`, with the same Booster UUID as gemlog2. Its predecessors include **Drives + GEM Debug** (`v1.2.0-gemlog1`) and **Drives + GEM Control** (`v1.2.0-gemctl1`). GEM loads `GEMCTL.ACC` from the root of its boot drive. The accessory receives input commands through GEMDRIVE C: and captures the current screen with its Atari palette. Studio uses its own command channel once launched.

Build the accessory in the atari-1040st checkout with `bash atari/build.sh OUTDIR gemctl`. Copy `GEMCTL.ACC` to the boot drive root. On the physical 1040ST, the Pico accepted USB requests after a C:-only installation in `/hd`, but GEM’s Desk menu showed only Desktop Info and both requests expired. Check for the **Remote** entry after boot. An alternate boot image can hold the accessory at `A:\GEMCTL.ACC` while GEMDRIVE C: provides its mailbox. Boot the new Drives app into GEM, then connect the Pico USB data cable. To disable the accessory for a subsequent boot, use File Manager to rename it to `GEMCTL.OFF`.

Start the existing private relay or use `--tty` directly. Set `ATARI_BENCH` to the atari-1040st checkout for its RC1 keyboard and screen codecs. Run the client from the VS Studio checkout.

```sh
export ATARI_BENCH=/data/projects/atari-1040st
python3 sidecart/gem_control.py --link "$HOME/vs-studio-link" status
python3 sidecart/gem_control.py --link "$HOME/vs-studio-link" screen /tmp/gem.png
python3 sidecart/gem_control.py --link "$HOME/vs-studio-link" crash
```

Use native Atari pixel coordinates from that screenshot. Open the drive or folder using `dclick X Y`. With the Studio icon visible, `launch-studio X Y` double-clicks once and waits for a reply from Studio. A matching reply identifies the active page. Use `control.py` for Studio actions. After quitting Studio, `gem_control.py` can capture GEM again. The desktop client also accepts `move`, `click`, `drag`, `tap` (Atari hex scancode plus optional Shift, Control or Alternate), `type` (using the Atari keyboard layout), and bounded `batch` commands. If an input request times out, inspect the screen before repeating it.

On the physical 1040ST, a double-click on drive C: returned an acknowledgement and the desktop stayed closed. Selecting the icon and choosing **File → Open** worked for the drive, the VSSTUDIO folder and the program. The following batch opened the selected target on the English TOS 1.00 desktop in ST Medium. Set `X` and `Y` to the center of the target icon in a fresh native screenshot. On another desktop layout, check the positions of File and Open first.

```sh
python3 sidecart/gem_control.py --link "$HOME/vs-studio-link" batch \
  "move $X $Y" 'down l' 'wait 130' 'up l' 'wait 180' \
  'move 84 4' 'wait 250' 'move 90 15' 'wait 150' 'down l' 'wait 130' 'up l'
```

After opening `C:\VSSTUDIO\VSTUDIO.PRG`, `control.py state` returned Tracks and `control.py arrange` returned Arrange. The next state request expired, and the camera showed GEM and then the Drives startup screen. After startup, `gem_control.py status` answered again.

To diagnose a freeze that also stops USB replies, build a separate program with `python3 build_studio.py --sidecart-control C --phase-probe VSPROBE.PRG`. Place it beside the matching `VSTUDIO.RSC` and launch it from GEM in ST Medium. The first four characters in the top left show the most recently entered stage and an eight-bit hexadecimal counter. Watch the counter across several frames. A single still image during normal execution also shows a stage. The diagnostic writes the marker directly to video RAM and to the screen buffer that Studio sends over USB.

| Code | Operation that follows the marker |
| --- | --- |
| AL, OP, IN | Allocate session memory, open the USB mailbox, initialize the engine and resources |
| RX, VS, SQ | Process incoming MIDI and identity, service VS protocol requests, service takes, audio, routing and sequencer |
| JS, EV, UI | Read joystick and mouse state, wait for a GEM event, handle input |
| TM, IO, ID | Read the system tick, poll the Studio mailbox, handle deadlines and identity results |
| DR, AR | Draw the page, draw Arrange |
| MH, CP, MS | Hide the mouse, copy the frame, show the mouse |

For an A: boot test, add the accessory to a copy of the Studio disk with `mcopy -i GEMBOOT.ST GEMCTL.ACC ::GEMCTL.ACC`. Pass `--disk GEMBOOT.ST --floppy-accessory` to the regression to boot that exact image with the accessory on A: only. The regression starts at GEM using a private copy of the disk. Pass `--harddisk-launch` to load the same binary from `C:\VSSTUDIO` and verify its resolved path in the GEMDOS trace. It drives the production dispatcher over a pseudo-terminal, captures the framebuffer, launches the application by mouse, checks GEMDOS Pexec, changes Studio pages, exits and queries the desktop again.

```sh
python3 -m sidecart.gem_gate --rom "$TOS100" --accessory "$OUTDIR/GEMCTL.ACC" \
  --bench "$ATARI_BENCH" --work "$NEW_WORK_DIRECTORY" --relay
```

## Remote debug log

Run both agents through the same relay with `--link` to capture the session. The relay appends private JSON lines to `~/.local/state/vs-studio/remote.jsonl`. Use `--debug-log PATH` to select another file. Each record has UTC time, monotonic nanoseconds, a relay session ID and a sequence number. Raw client input, serial writes and serial reads include every byte in hex, including retries and partial replies. Decoded entries include the transaction ID, GEM RC1 text, Studio fields and results. The relay records rejected requests, missing replies after five seconds, dropped FIFO output and disconnects. Direct clients opening the tty bypass the relay.

With **Drives + GEM Debug**, add `--pico-stats` to sample both guest mailboxes once per second. Each sample includes the ID last stored successfully, SD store failures and locks, pending state, and the times and counts of guest attempts to open each inbox. The Pico also retains the last 128 GEMDRIVE dispatches in RAM across USB disconnects while it stays powered. The relay retrieves them in order. Each pair in `calls` contains Pico uptime in milliseconds (32-bit) and the cartridge command ID from the pinned firmware’s `rp/src/include/gemdrive.h`. A nonzero `lost` counts overwritten dispatches. Hatari uses a host directory for GEMDOS and reports its Pico-only measurements as JSON null.

To capture the CRT on a stalled request or serial I/O failure, add `--camera /dev/v4l/by-path/DEVICE --evidence DIRECTORY`. The directory must already exist. One worker opens the camera briefly per fault and records the JPEG path or the capture error. Read the original request, cartridge response and matching Atari acknowledgement separately when diagnosing a freeze. A USB write alone establishes only that Linux accepted those bytes.

```sh
tail -F ~/.local/state/vs-studio/remote.jsonl | jq --unbuffered -c 'select(.event=="awaiting_reply" or .event=="camera_saved" or .event=="closed" or (.event=="reply" and .message.result=="expired"))'
```

The Hatari gate accepts `--relay --debug-freeze` to suspend the guest with a GEM request pending, exercise the bridge deadline, resume GEM and compare the logged screen bytes with the guest capture.

### Count reports in a drive trace

Make a private copy of one session's JSON Lines log. Use the inclusive
Pico drive sequence numbers from its diagnostic history. The Linux log
line number, relay message counter and Pico time in milliseconds are
different quantities.

```sh
python3 -B -m sidecart.drive_window "$LOG" "$FIRST" "$LAST"
python3 -B -m sidecart.trap_records "$LOG"
python3 -B -m sidecart.tos_records "$LOG"
```

`drive_window` summarizes a contiguous interval. It rejects a missing
page, overlapping sequence, reported loss, inconsistent owner, backwards
timestamp or relay change within the interval. Use a single boot capture
when counters reset. An entry under `exit_owners` counts a Pterm report.
Look for a matching `termination` frame on diagnostic builds to see the
actual opcode. Frame records may also report a corrected dispatch,
refusal or restored status. A retained TOS record can predate its
observation. Repeated copies alone cannot count crashes.

Use `--opens-only` to check idle polling. Exit 0 requires only Fopen
calls, exit 1 means another operation was present, and exit 2 indicates
an invalid or incomplete range. With a relay log,
`client_inputs_between_pages` counts local requests strictly between
the first and last included pages. Raw history has no such evidence
and reports null. A physical mouse action is outside this measurement.
The two record extractors exit 1 when no matching records exist.

### Physical 1040ST, 7 December 2026

The SD card read-back of `v1.2.0-gemlog1` matched SHA-256 `52d681c98d77d20110972b791990adb0d9bbc97a21de12839f28f89363a2aa81`. The SC1224 displayed that version after launch. Over USB, `gem_control.py status` returned `ok` and `rez=1`. GEM opened `C:\VSSTUDIO\VSPROBE.PRG` when the relay selected its icon and chose File → Open. The CRT showed Tracks, four bombs, then the Drives startup screen. The probe had polled the Studio inbox three times. The Pico had stored zero Studio requests.

Pico diagnostic replies continued through the incident. The drive trace contained two Pterm dispatches followed by a drive reset, then the GEM accessory resumed polling. The first trace download reported 24 overwritten dispatches from before USB attachment. Subsequent trace downloads through crash capture reported zero lost. After GEM returned, the relay opened `CRASHVW.TOS`. It displayed exception `$04`, saved PC `$00000020`, and SR `$2300`.

The same probe bytes and boot accessory passed `python3 -m sidecart.gem_gate` with `--harddisk-launch --floppy-accessory --relay` in Hatari using the bench TOS 1.00 ROM. For this gate the local disk copy named the probe `VSTUDIO.PRG`. GEM launched it, Studio answered Tracks / Arrange / Tracks, and GEM answered again after exit. Gate exit code 0.

The regular `C:\VSSTUDIO\VSTUDIO.PRG` also reached Tracks, showed two bombs and returned to GEM. The relay captured 9,024 consecutive events across launch and crash-reader navigation, with zero Studio transmissions. Two subsequent drive resets preceded the reader's report of exception `$03`, PC and access address `$000110B1`, SR `$0304`. That report cannot identify the first exception.

The updated accessory and bench codec support `gem_control.py crash` on the bench TOS 1.00 ROM. Run it once at GEM before launching Studio and again as soon as GEM responds after a failure. The query copies the 108 saved bytes without clearing the record. A valid reply contains `present`, `raw_hex`, `exception`, `pc` and `sr`. Bus and address errors also carry `access` and `instruction`. An empty record returns `{"present": false}`. A timeout leaves the record unknown. Identical bytes across two reads cannot distinguish a retained report from an identical new fault.

Add `--check-crash` to the Hatari GEM gate to verify a cold empty record and two byte-exact reads of a debugger-supplied address-error frame through the relay. The gate then launches the regular Studio PRG, switches pages, exits and reads GEM again.

### Bench RAM workaround

The 1040ST READLOG display recorded 29 idle byte mismatches in 96 samples. The first mismatch read `$E0` at `$00DC26` after a write of `$00`. The low-bank active samples and both upper-bank samples returned zero mismatches. These readings cover the particular locations and access patterns that READLOG sampled.

Build a separate boot disk with `python3 diagnostics/build_ramhold.py GEMDIAG.ST RAMSAFE.ST`. Use a source image without an AUTO folder. The builder copies the disk and adds `AUTO/RAMHOLD.PRG`. On this bench, load it from the actual TOS boot drive. Selecting an image for floppy A does not establish which drive supplied the startup files.

RAMHOLD runs before GEM. It shrinks its program block to its code and stack, then asks GEMDOS for a separate block covering `$00D000` through `$00DFFF`. It checks both ends before calling Ptermres. The reservation also consumes the prefix of the separate block below the suspect region. If GEMDOS cannot supply the region, RAMHOLD displays a refusal and returns. To disable it, rename the guard in the boot drive's AUTO folder with a non-PRG extension and restart.

GEMDRIVE v1.2.0 uses PE_GO followed by Mfree on the child's basepage under TOS 1.00. Run `diagnostics/test_ramhold_owner.sh "$TOS100" RAMSAFE.ST` to exercise this cleanup sequence with the Atari ROM in Hatari. With the original guard, freeing the basepage made the suspect region available for allocation again. With the separate block, the parent's subsequent 32 KiB allocation started at `$00E000`. The guest uses the ROM file loader and tests the ownership sequence independently of the cartridge transport.

Pass `--check-ramhold --floppy-accessory --harddisk-launch` to the Hatari GEM gate with the guarded image. The gate writes a marker to the reserved region in the emulator, starts Studio, changes pages, exits, then verifies that a late launch of the guard refuses the occupied region and returns to GEM. It checks all 4,096 marker bytes. The RAMHOLD program itself never writes the marker.

On December 7 the cartridge File Manager returned byte-identical copies of the installed `C:\AUTO\RAMHOLD.PRG`, the updated `C:\GEMCTL.ACC`, the original accessory renamed to `C:\GEMCTL.RBK`, and the separate 737,280-byte `RAMSAFE.ST` image. In the C: boot test under Hatari, the GEMDOS trace showed RAMHOLD calling Ptermres before the accessory and Studio loaded. Studio answered Tracks, Arrange and Tracks, then exited to GEM.

On the physical Atari, Drives showed `RAMSTUD.ST` on A: and `/hd` on C:. The CRT showed the RAMHOLD reservation message followed by four bombs. The startup message and four bombs appeared a second time before GEM opened. Studio had not been launched. Both boot drives contained guards with the same message, so the CRT does not identify which binary ran. The message is printed before the call to Ptermres.

After USB reconnection, `gem_control.py crash` read exception 4, saved PC `$0000A578` and SR `$2300`. The next stack words were `0049 0000 A604`, consistent with an Mfree call on `$0000A604`. The saved PC is outside the suspect page. A second read after the desktop returned yielded the same 108 bytes. These reads do not identify the instruction bytes at the time of the fault.

On the next physical boot, File Manager read back the revised `C:\AUTO\RAMHOLD.PRG` and its predecessor, `C:\AUTO\RAMHOLD.OLD`, byte for byte. The CRT showed the new guard's distinct `$D000-$DFFF (separat` text followed by four bombs. GEM then opened. This identifies the C: build that ran and places the fault before a Studio launch. The startup message precedes Ptermres, so the physical reservation after process exit remains unverified.

After booting the separate-block guard, the USB crash reader returned the same 108 bytes as before. GEM opened drive A: in response to a USB double-click. After Marc clicked the scrollbar with the physical mouse, two bombs appeared and the mouse froze. The crash reader timed out before returning a record for that event.

The v1.2.0 GEMDRIVE rename handler reads its source path into A5. The drive selector expects that path in A4. The gemlog2 build copies A5 to A4 before selecting the drive. To check this path, run `python3 sidecart/test_rename_hatari.py TOS.IMG BOOT.BIN gemdrive.lst` with the assembled cartridge and its matching vasm listing. On the bench TOS 1.00 ROM the original handler missed the cartridge when the source was on C: and the caller's A4 pointed to A:. The revised handler routed all four combinations of source and caller drives correctly. The test inspects the filename pair at the cartridge transport entry.

For the physical recovery boot, File Manager read back the 1,129,472-byte gemlog2 UF2 with SHA-256 `9f948a93e1c342821f69f7730ff5f5da95093d0c23c3907836c0c9a56e5b91e0`. After renaming the C: guard to `RAMHOLD.OFF`, both it and `RAMHOLD.OLD` read back byte for byte. Booster accepted the separate app. The CRT showed `v1.2.0-gemlog2`, C: mapped to `/hd`, and an empty drive A: setting. GEM opened. The firmware and startup guard both changed on this boot, so reaching GEM cannot isolate the effect of either change. While GEM was visible, `booster.py status` reported `offline`. This build takes control commands over USB CDC.

### Upper-RAM comparison

On gemlog2 the physical Atari opened C: and its VSSTUDIO folder over USB. After a horizontal scroll it still acknowledged commands, but part of the window was visibly shifted on both the CRT and the native screenshot. Studio returned Tracks after launch. The next Studio query expired and GEM returned. The saved frame reported exception 3, PC `$0001E62A`, instruction `$60D9` and access address `$0001E603`. Four saved address registers agree with the linked addresses of `label`, `box` and `__divsi3` at text base `$0001E05A`. At offset `$5CE` the matching on-card binary contains `$20D9`, the fourth longword move in `studio_present`. The recorded register values and branch destination are consistent with the changed instruction. A second launch yielded a different record, exception 2, with PC `$40FC4CFA`.

Build a separate comparison copy with `python3 diagnostics/build_upperstudio.py VSTUDIO.PRG UPPER.PRG`, using the actual control PRG from the disk. Run it in the Studio directory with the same RSC. Its entry prints the relocated Studio address, and the regular program starts 512 KiB farther into the same process. Each absolute relocation moves by the same amount. It uses the ordinary GEM program loader, with one basepage and one return to GEM. This test needs enough free contiguous memory for the larger image.

The 1 MiB Hatari gate, `python3 -m sidecart.gem_gate --upper-image UPPER.PRG` with the normal ROM, accessory, bench and work arguments, launched it twice from A: on TOS 1.00. With `--harddisk-launch`, it launched twice from C: on TOS 1.04. Both gates observed Studio executing in upper RAM, switching pages, exiting and returning control to GEM. With the TOS 1.00 host-folder adapter, the first C: launch worked and the second reported “Program too large”.

On the physical 1040ST, File Manager read back all 590,085 bytes of `C:\VSSTUDIO\UPPER.PRG`. GEM opened the folder over USB and acknowledged the double-click. The CRT showed the program filename, a blank screen, the Drives startup message and then GEM. Studio's state and info requests expired. After GEM returned, the accessory answered again. The crash records before and after launch both reported exception 4, SR `$2304` and PC `$00000020`. Only bytes 103 through 105 of the 108-byte record changed. Neither an upper-RAM address banner nor a Tracks acknowledgement was captured.

To check the normal C: executable before running it, use `python3 diagnostics/build_loadcheck.py --c-studio VSTUDIO.PRG LOADC.TOS` with the exact reference PRG from that installation. Open LOADC in GEM. It reads the file CRC, reports the largest free GEMDOS block while the checker is resident, then compares the loaded TEXT and DATA to the reference in 256-byte blocks. It leaves the report visible until a keypress. On TOS 1.00 in Hatari the checker accepted the matching C: copy and rejected a file differing by one byte before loading it. This measures one diagnostic load at the address GEMDOS reports.

On the physical C: drive all 13,684 bytes of LOADC matched the Hatari-tested file on read-back. GEM acknowledged the double-click. The CRT showed the Drives startup text before a checker result appeared. The subsequent GEM crash query expired. A separate 720 KB image with LOADC, the boot accessory and DESKTOP.INF allows TOS to load the same checker from A: and still check the same Studio installation on C:. Hatari TOS 1.00 passed the matching-file and changed-file cases with this disk.

After the Atari returned to GEM, `gem_control.py crash` answered successfully and reported an empty record. The Pico's continuous drive history recorded an Fopen at sequence 1049. The next dispatch was the Drives reset at sequence 1050, about 43 minutes later. No C: Pexec dispatch reached the Pico between the LOADC double-click and that reset. Pico diagnostics continued over USB throughout the interval. These observations locate the last recorded drive activity. They do not supply an Atari exception address.

File Manager read back all 737,280 bytes of `/floppies/LOADC.ST` on the physical cartridge. Its SHA-256 was `5886e40f1e1f27fd5f177a53e6ce0e855dc278e2e0d0daf72164376b2c4cf74e`. The first camera frame after the request to return to Booster already showed eleven bombs on the File Manager QR screen. The host sent its Drives launch request over ten seconds after that frame. The diagnostic on A: had not been selected.

With `/floppies/LOADC.ST` selected in gemlog2, GEM opened A: over USB and displayed 22,398 bytes in three files. Opening `A:\LOADC.TOS` checked `C:\VSSTUDIO\VSTUDIO.PRG` on the physical 1040ST. The CRT reported disk CRC `$20A48696` matching the reference, largest free block `$000D556E`, loaded TEXT base `$00022B9E` and “PASS: loaded TEXT and DATA match.” The Pico recorded the corresponding GEMDRIVE Pexec dispatch at sequence 401. This run stopped at the checker's key prompt before executing Studio.

On the next physical desktop, the crash reader already showed exception 4, SR `$2304` and PC `$80000020`. GEM acknowledged a double-click on C:. Its window reported 2,704 bytes in ten items and the CRT showed four bombs before the icons appeared. The probe had not been launched. The Pico recorded Fsfirst, ten Fsnext calls and a DTA release. The final 128 retained dispatches were Pterm, and the trace reported 20 overwritten entries. The GEM screenshot and subsequent crash requests expired while Pico diagnostics continued. The earlier PC cannot be assigned to the directory fault from this capture.

To run the startup probe without opening the C: directory, copy `LOADC.ST` to `PROBEA.ST` and add the phase-probe binary as `VSTUDIO.PRG` beside its matching `VSTUDIO.RSC`. Leave the existing accessory and checker on the copy. On the 1 MiB TOS 1.00 Hatari gate, `python3 -m sidecart.gem_gate` with `--disk PROBEA.ST --floppy-accessory --relay` launched that image, switched Tracks → Arrange → Tracks, exited and reacquired GEM. Studio's control mailbox is still on C: during this comparison.

File Manager read back all 737,280 bytes of `/floppies/PROBEA.ST` on the cartridge. SHA-256 was `104ca74f2da01303617b4c5b70743b9171b2af50ce37416c0425d9022ea5ec0b`. On that image, `test_studio_hatari.py --sidecart-control` passed the seven-page, six-desk, joystick, mouse and transport checks with the virtual VS-1680. The first physical Drives countdown after staging finished with `LOADC.ST` still selected on A:.

The physical gemlog2 setup now selects `/floppies/LOADC.ST` with the probe installed as `A:\VSTUDIO.PRG`. File Manager read back the complete default image with the same SHA-256 as `PROBEA.ST`. The previous three-file disk is on the card as `/floppies/LCBK6E35.ST`. Its read-back matched the original SHA-256 starting with `5886e40f`. To use the original disk again, select `LCBK6E35.ST` for drive A in the Drives setup.

On the physical 1040ST, the A: window showed 107,625 bytes in five items. The crash query returned an empty record before GEM acknowledged a double-click on `A:\VSTUDIO.PRG`. The CRT showed Tracks reading the mixer, then eight bombs, then the desktop. The Pico recorded three Studio mailbox opens, zero Studio commands, and a Pterm dispatch at sequence 8038. GEM read the subsequent crash request and stopped polling after sequence 8094 without delivering the record.

After a warm reset, the USB crash query returned exception 4, SR `$2308`, PC `$00002918`. Its exception number differs from the eight bombs captured before the reset. A single USB click inverted the A: icon and label. A USB double-click opened its directory window. The CRT showed the five-item count and two bombs before the file icons appeared. The Pico's last two drive dispatches were Pterm (9079 and 9080). The native screenshot request expired. Studio had not been opened after the reset.

On the same probe disk in 1 MiB Hatari with the bench TOS 1.00 ROM, add `--check-selection` to the `python3 -m sidecart.gem_gate --floppy-accessory --relay` invocation. It closes the saved A: window, reopens it with a double-click and selects each of the first two files in turn. It compares their label pixels in native screenshots, then runs the usual Studio launch, page changes, exit and desktop reacquisition checks. All passed. In a separate run, replacing the second click with pointer motion left the first file selected and the highlight check failed.

For the physical-drive comparison, Fedora wrote the VS Studio v1.0.0 release image to a 720 KB floppy. The write-time read-back passed, but an independent read found 12 tracks with different bytes. After rewriting those tracks, a full read returned 1,440 of 1,440 sectors and matched the release SHA-256 `93dad245bd44099ecf809f4d1d96285c4009c78437d4696ed6f11f78d701f145`. With the SidecarTridge disconnected from the Atari cartridge port, the 1040ST's built-in drive opened that floppy in GEM. The CRT showed 84,208 bytes in six items and the physical mouse selection highlighted `START.TXT`. Marc confirmed the Pico USB cable remained connected. The camera then captured GEM opening the release VSTUDIO.PRG and reaching Tracks with level values and fader caps on all eight visible strips.

Marc reported stable operation on the release floppy. A later CRT capture showed all eight visible track statuses had changed from `Status ?` to `Play`. Studio displayed “V-Track name received.” The duration of uninterrupted operation was not measured.

To compare with the cartridge installed, keep the same physical release floppy in the built-in drive. In Drives setup, use `F` to set Floppy to No before entering GEM, then open the release PRG on A:. The cartridge floppy initialization checks this flag before installing its BIOS and XBIOS vectors. This comparison still includes the other enabled cartridge drivers and any accessories loaded at boot.

### GEMDRIVE file reads

In gemlog2, a GEMDOS `Fread` of 512 bytes from the release `VSTUDIO.RSC` returned `$46583231` even though the driver copied all 512 bytes. The destination included the slot at BIOS disk buffer offset `$100` where the driver kept the accumulated byte count. File data overwrote the saved registers. The gemlog3 USB and gemwifi2 Wi-Fi builds save the affected registers on the driver's private stack.

Run `python3 sidecart/test_fread_hatari.py TOS.IMG BOOT.BIN gemdrive.lst VSTUDIO.ST` with the cartridge binary, its matching assembler listing and the Studio release disk. A user-mode caller enters the assembled driver through GEMDOS trap 1. The Hatari debugger supplies the peripheral replies. The check compares the returned count or error, user stack, copied resource bytes and surrounding memory. The six cases cover even and odd destinations overlapping the old save slot, a multi-block read, a short read, EOF and a disk error.

The USB package has SHA-256 `27c89f5c5b86214cab2fd4001b71bc6fb90f43a587e7aecafec98a75f4241988`. Its extracted 25,124-byte Atari driver has SHA-256 `710b2ccd79e115161dfcee2053182d88b02c915dae5161b4654dd42ed4a9955c`. The gemlog2 negative control failed the 512-byte case. The revised driver returned 512, 511, 4113, 13, 0 and -90 for the six respective cases.

On the physical Pico W, `picotool verify` matched the installed gemlog2 image before the update. After installing gemlog3 and restoring 512 bytes of erased padding at the end of its final flash sector, an independent read-back matched all 565,248 bytes (`cmp`, exit 0). The Atari driver extracted from that read-back passed all six file-read cases on TOS 1.00 and 1.04.

On the next physical boot GEM answered its USB status and screen requests in Medium. The first two opens of A: drew the six release-floppy icons. On the first open, successive USB clicks selected DESKTOP.INF and START.TXT, with both label changes confirmed in native screenshots. On the third open, the CRT showed 84,208 bytes in six items and four bombs before any file icons appeared. Studio had not launched. Both the screenshot request and the crash query expired while the Pico continued reporting diagnostics over USB. The trace ended with 146 consecutive termination dispatches (`$044C`), with no reported history loss. The existing exception 3 record was read before opening A: and does not identify the four-bomb fault.

### Preserving the caller’s disk buffer

The USB and Wi-Fi remotes both use GEMDRIVE file operations. In the previous watchdog builds, a single `Fwrite` from the TOS BIOS disk buffer returned 512, but the driver replaced the first 36 payload bytes with its cartridge wait routine. Those incorrect bytes reached the SD file. The revised driver reserves space for the two wait routines above its private stack. Startup can still use the BIOS buffer before the driver has a stack of its own.

Run `python3 sidecart/linux/test_dskbuf.py --hatari HATARI --tos TOS.IMG --plugin drives-emulator.mdfw --flash FLASH.BIN --work NEW_DIRECTORY` with the native Drives build and a flash configuration mapping C: to `/hd`. The probe seeds the buffer after creating the destination, makes one write, snapshots the source in the guest, and compares the SD file from Linux. It also checks a read, close, idle mailbox open and directory enumeration. On TOS 1.00 the archived USB-only and dual-transport drivers both failed. The revised dual-transport driver preserved all 512 bytes on TOS 1.00 and 1.04.

## Gaps / not covered

The repaired file-read case has been reproduced in Hatari. Its connection to the physical GEM directory and Studio launch crashes is unconfirmed. The separate Hatari GEM desktop check first captured an opened drive A: window with its file count visible and its interior still blank. An unchanged repeat passed directory selection, Studio launch, page changes, exit and return to GEM. That desktop check uses Hatari's drive adapter. The cartridge bus and SD timing still need a hardware comparison.

The Wi-Fi emulator check uses a loopback socket. The physical CYW43 radio, SD timing and simultaneous drive activity under a wireless client still need a hardware run.

The address observed by READLOG does not identify a failed RAM chip or establish that every fault is confined to this region. ROM routines, GEM or code that accesses absolute addresses can still encounter hardware faults. The December 7 physical boot with RAMSTUD.ST selected reached GEM, where the old accessory rejected the new crash query. That boot did not confirm the reservation.

The one-minute virtual-recorder test (`test_studio_hatari.py --sidecart-control --soak-minutes 1`) timed out on its second mouse click on Session in two C: boots with RAMHOLD and one without it. Studio played and stopped the virtual recorder on each run. The timeout is reproducible without the reservation. Its cause and its relationship to physical input remain open.

The cause of the physical return to GEM and the reliability of repeated launches with this firmware are still open. Physical GEMDRIVE latency and sustained hardware stability still need measurement. Hatari uses its GEMDOS folder adapter and a pseudo-terminal. It warns about incomplete hard-drive functionality on TOS 1.00. The VM tests exercise the file operations this control path uses. An identity round trip includes the recorder sending a reply. A fader action or MMC transport command has different timing.
