"""Cold-boot the Drives firmware, then repeat the physical GEM file-selection test."""
import argparse
from contextlib import ExitStack
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import tty

from PIL import Image, ImageOps

from ..gem_control import Desktop
from ..ports import replies
from .cpu_trace import archive


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def labels(image):
    if image.size != (640, 200):
        raise ValueError(f"expected ST Medium capture, got {image.size}")
    return [image.crop((x - 20, 72, x + 20, 78)).convert("RGB")
            for x in (104, 176, 248, 320, 392, 464)]


def sample(fd, request):
    wire = json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n"
    for record in replies(fd, wire, 3, .25, 640):
        if record.get("diag") == request["diag"] and record.get("after") == request.get("after"):
            return record
    raise TimeoutError("no matching Drives diagnostic reply")


def hatari_command(fifo, command):
    fd = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
    with os.fdopen(fd, "w") as commands:
        commands.write(command + "\n")


def video_frame(fifo, work, *, full_color=False):
    # Each screenshot is new. Use a unique filename to avoid reading an older
    # frame, and wait for the complete PNG before decoding it.
    path = work / f"frame-{time.monotonic_ns()}.png"
    hatari_command(fifo, "hatari-debug screenshot " + path.name)
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline:
        if path.exists():
            data = path.read_bytes()
            if data.endswith(b"IEND\xaeB\x60\x82"):
                with Image.open(BytesIO(data)) as screen:
                    if screen.size not in ((640, 200), (640, 400)):
                        raise ValueError(f"unexpected Hatari video size {screen.size}")
                    normalized = screen.convert("RGB").resize((640, 200), Image.Resampling.NEAREST)
                path.unlink()
                # ST Medium uses only the ends of each colour channel here.
                if full_color:
                    return normalized
                return normalized.point(lambda channel: 255 if channel >= 128 else 0)
        time.sleep(.02)
    raise TimeoutError("Hatari did not capture a complete video frame")


def investigate(fd, fifo, work, log):
    # The debugger has its own route to the CPU even if GEM stops polling.
    try:
        (work / "fault.ini").write_text(
            "cpureg\nsavebin fault.bin $380 #108\nscreenshot failure.png\ndisasm pc\n")
        hatari_command(fifo, "hatari-debug parse fault.ini")
        deadline = time.monotonic() + 2
        while not (work / "failure.png").exists() and time.monotonic() < deadline:
            time.sleep(.02)
    except OSError as error:
        log("debugger_error", error=str(error))
    try:
        state = sample(fd, {"diag": 1})
        log("failure_state", **state)
        cursor = max(0, state["drive_seq"] - 256)
        while cursor < state["drive_seq"]:
            batch = sample(fd, {"diag": 2, "after": cursor})
            log("drive_history", **batch)
            if batch["through"] <= cursor:
                break
            cursor = batch["through"]
    except (OSError, ValueError, KeyError, RuntimeError) as error:
        log("diagnostic_error", error=str(error))


def run(args):
    # Import the bench codec after the controller package. The bench also ships
    # an unrelated module named sidecart.py.
    sys.path.insert(0, str(args.bench / "scripts"))
    import remote
    import stprobe

    fw = args.firmware
    tool = fw / "tools/dev/md_settings.py"
    plugin = fw / "build/drives-emulator.mdfw"
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    boot_disk = args.disk
    if args.child_exit:
        from .child_exit import image
        boot_disk = image(args.disk, work, args.child_exit)
    sd = work / "sd"
    drive = sd / "hd"
    drive.mkdir(parents=True)
    shutil.copyfile(args.accessory, drive / "GEMCTL.ACC")
    subprocess.run(["mcopy", "-i", args.disk, "::DESKTOP.INF", drive / "DESKTOP.INF"], check=True)
    label_row = (67, 71, 500, 81)
    with Image.open(args.reference) as screen:
        expected = labels(screen)
        row = screen.crop(label_row).convert("RGB").tobytes()
    if any(label.getextrema() != ((0, 255),) * 3 for label in expected):
        raise ValueError("reference must show all six unselected release disk filenames")

    home = work / "home"
    home.mkdir()
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    flash = work / "flash.bin"
    seed = work / "seed.bin"
    fifo = work / "hatari.fifo"
    base = [args.hatari, "--machine", "st", "--tos", args.tos, "--memsize", "1",
            "--monitor", "rgb", "--harddrive", "none", "--sound", "off",
            "--borders", "off", "--statusbar", "off", "--drive-led", "off",
            "--aspect", "off", "--zoom", "1", "--confirm-quit", "off", "--md-sd", sd, "--md-firmware", plugin]
    # GEMDOS tracing in this Hatari fork substitutes its own cartridge header.
    # Leave it off so TOS enters the guest bytes supplied to the firmware build.
    with (work / "seed.log").open("w") as stream:
        subprocess.run([*base, "--md-option", f"flash={seed}", "--benchmark", "--run-vbls", "450"],
                       cwd=work, env=env, stdout=stream, stderr=subprocess.STDOUT, timeout=30, check=True)
    floppy_settings = ["FLOPPY_ENABLED=false"]
    hatari_disk = boot_disk
    if args.empty_floppy_slots or args.cartridge_floppy:
        floppies = sd / "floppies"
        floppies.mkdir(exist_ok=True)
        floppy_settings = ["FLOPPY_ENABLED=true", "FLOPPY_DRIVE_B="]
        drive_a = ""
        if args.cartridge_floppy:
            shutil.copyfile(boot_disk, floppies / "VSTUDIO.ST")
            floppy_settings.append("FLOPPY_FOLDER=/floppies")
            drive_a = "/floppies/VSTUDIO.ST"
            hatari_disk = "none"
        floppy_settings.append(f"FLOPPY_DRIVE_A={drive_a}")
    subprocess.run([sys.executable, tool, "-o", flash, seed, "GEMDRIVE_ENABLED=true",
                    "GEMDRIVE_FOLDER=/hd", "GEMDRIVE_DRIVE=C", *floppy_settings,
                    "ACSI_ENABLED=false", "RTC_ENABLED=false"], check=True)
    with ExitStack() as stack:
        evidence = stack.enter_context((work / "events.jsonl").open("w"))
        def log(event, **fields):
            print(json.dumps(dict(time=time.monotonic(), event=event, **fields)), file=evidence, flush=True)

        master, slave = os.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        env.update(VS_EMUMD_PTY=os.ttyname(slave), EMU_ROM4_DUMP=str(work / "rom4.bin"))
        if args.pico_watchdog_gate:
            env["VS_EMUMD_STALL_FILE"] = str(work / "stall-firmware")
        output = stack.enter_context((work / "hatari.log").open("w"))
        cpu_trace = work / "cpu-exceptions.raw"
        process = subprocess.Popen([*base, "--trace", "cpu_exception", "--trace-file", cpu_trace, "--md-option", f"flash={flash}", "--cmd-fifo", fifo,
                                    "--disk-a", hatari_disk, "--protect-floppy", "on",
                                    "--fast-forward", "on" if args.fast_forward else "off"], cwd=work, env=env, stdout=output,
                                   stderr=subprocess.STDOUT)
        desktop = Desktop(master, remote)
        def send(command):
            log("guest_request", command=command)
            token, ack = desktop.send([command])
            log("guest_ack", command=command, ack=ack)
            return token, ack

        def directory_mouse(gesture, x, y):
            if args.directory_mouse == "accessory":
                send(f"{gesture} {x} {y}" + (" l" if gesture == "click" else ""))
                return
            # GEM's hello reads graf_mkstate. All motion and button events
            # in this arm enter through the emulated keyboard controller.
            log("ikbd_mouse", gesture=gesture, x=x, y=y)
            for _ in range(16):
                _, ack = send("hello")
                dx, dy = x - ack["x"], y - ack["y"]
                if abs(dx) <= 1 and abs(dy) <= 1:
                    break
                # Small final corrections also work with TOS mouse acceleration.
                sx = max(-100, min(100, int(dx / 2) or dx))
                sy = max(-100, min(100, int(dy / 2) or dy))
                hatari_command(fifo, f"hatari-event mousemove {sx} {sy}")
                time.sleep(.08)
            else:
                raise RuntimeError(f"IKBD mouse missed ({x}, {y}), last position ({ack['x']}, {ack['y']})")
            if gesture == "click":
                hatari_command(fifo, "hatari-event leftdown")
                time.sleep(.08)
                hatari_command(fifo, "hatari-event leftup")
            elif gesture == "dclick":
                hatari_command(fifo, "hatari-event doubleclick")

        def snapshot(name, target, check_row=False):
            # The AES may acknowledge a click before the desktop repaints.
            def matches(image):
                pieces = labels(image)
                return (all(a.tobytes() == b.tobytes() for a, b in zip(pieces, target))
                        and (not check_row or image.crop(label_row).tobytes() == row))

            if args.capture == "usb":
                # GEM can acknowledge the mouse while only the window border
                # is drawn. Verify the real display is settled before asking
                # the accessory to spend time saving and transmitting it.
                deadline = time.monotonic() + 10
                while not matches(video_frame(fifo, work)):
                    if time.monotonic() >= deadline:
                        raise RuntimeError(f"Hatari display did not settle in {name}")
                    time.sleep(.05)
            deadline = time.monotonic() + 5
            while True:
                if args.capture == "video":
                    image = video_frame(fifo, work)
                else:
                    token, _ = send("shot")
                    raw = desktop.fetch(token, "screen", 32034)
                    png = stprobe.degas_to_png(raw, native=True)
                    with Image.open(BytesIO(png)) as screen:
                        image = screen.convert("RGB")
                image.save(work / (name + ".png"))
                if matches(image):
                    log("display", screen=name, sha256=hashlib.sha256(image.tobytes()).hexdigest())
                    return
                if time.monotonic() >= deadline:
                    raise RuntimeError(f"unexpected directory labels or selection in {name}")
                time.sleep(.05)

        try:
            log("boot", argv=sys.argv, hatari=digest(args.hatari), tos=digest(args.tos), floppy=digest(boot_disk), firmware=digest(plugin),
                accessory=digest(args.accessory), reference=digest(args.reference), capture=args.capture, fast_forward=args.fast_forward)
            # Firmware creates this mailbox before handing the machine to GEM.
            deadline = time.monotonic() + 75
            while not (drive / "VSCTRL/READY.VS1").exists():
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError("Drives did not initialize its GEMDRIVE mailbox")
                time.sleep(.05)
            # The accessory discards any pending request on startup. Wait for
            # its own GEMDOS polling through the driver before sending a token.
            while time.monotonic() < deadline:
                try:
                    state = sample(master, {"diag": 1})
                except TimeoutError:
                    continue
                if state["gem"]["polls"]["opens"] >= 2:
                    log("accessory_ready", **state)
                    break
                time.sleep(.05)
            else:
                raise TimeoutError("GEM accessory did not start polling")
            _, ack = send("hello")
            if ack["rez"] != 1:
                raise RuntimeError("accessory did not start in ST Medium")
            _, initial = send("crash")
            if initial.get("crash") != {"present": False}:
                raise RuntimeError("unexpected crash record on a fresh boot")
            snapshot("initial", expected, check_row=True)
            directory_mouse("move", 180, 70)
            closed = [Image.new("RGB", label.size, (0, 255, 0)) for label in expected]
            for index in range(1, args.rounds + 1):
                prefix = f"{index:03}-"
                directory_mouse("click", 76, 21)
                snapshot(prefix + "closed", closed)
                directory_mouse("dclick", 34, 28)
                snapshot(prefix + "opened", expected, check_row=True)
                for selected, x in enumerate((104, 176)):
                    directory_mouse("click", x, 53)
                    target = expected.copy()
                    target[selected] = ImageOps.invert(expected[selected])
                    snapshot(prefix + f"selected-{selected + 1}", target)
                state = sample(master, {"diag": 1})
                log("round", index=index, **state)
            _, end = send("crash")
            if end.get("crash") != initial["crash"]:
                raise RuntimeError(f"new TOS crash record: {end.get('crash')}")
            if args.child_exit:
                from .child_exit import compare
                compare(args.child_exit, work, lambda request: sample(master, request), send, log)
            if args.pico_watchdog_gate:
                from .test_supervision import exercise_firmware
                exercise_firmware(work, master, fifo, sample, hatari_command, log)
            if args.studio_reference:
                with Image.open(args.studio_reference) as reference:
                    title = reference.convert("RGB").resize((640, 200), Image.Resampling.NEAREST)
                logo = (0, 0, 90, 10)
                active, inactive = title.getpixel((170, 0)), title.getpixel((255, 0))
                if active == inactive or len(title.crop(logo).getcolors() or []) < 2:
                    raise ValueError("reference must show Studio with Tracks selected")
                send("move 275 53")
                send("dclick 392 53")
                for page, key in (("tracks", None), ("arrange", "2"), ("tracks-again", "1")):
                    if key:
                        hatari_command(fifo, "hatari-event keypress " + key)
                    deadline = time.monotonic() + 15
                    while True:
                        image = video_frame(fifo, work, full_color=True)
                        pixels = (image.getpixel((170, 0)), image.getpixel((255, 0)))
                        wanted = (inactive, active) if key == "2" else (active, inactive)
                        if image.crop(logo).tobytes() == title.crop(logo).tobytes() and pixels == wanted:
                            image.save(work / ("studio-" + page + ".png"))
                            log("studio_page", page=page)
                            break
                        if time.monotonic() >= deadline:
                            image.save(work / "studio-unexpected.png")
                            raise RuntimeError(f"Studio did not display {page}")
                        time.sleep(.1)
                print("PASS GEM launched A:\\VSTUDIO.PRG and Studio switched Tracks / Arrange / Tracks")
            if args.watchdog_gate:
                from .test_supervision import exercise
                exercise(work, master, fifo, process, hatari_command, sample, log,
                         watchdog_build=state.get("runtime_watchdog") is True, peer_host=args.peer_ssh,
                         expected_guest="studio" if args.studio_reference else "gem")
            print(f"PASS {args.rounds} directory reopens, six matching file labels per reopen, "
                  f"{2 * args.rounds} selection changes and empty TOS crash record at end of directory checks")
        except Exception as error:
            log("failure", error=str(error))
            investigate(master, fifo, work, log)
            raise
        finally:
            already_failed = sys.exc_info()[0] is not None
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
            if cpu_trace.exists():
                try:
                    archive(cpu_trace)
                except (OSError, RuntimeError) as error:
                    log("trace_archive_error", error=str(error))
                    if not already_failed:
                        raise


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name, help_text in (("hatari", "EmuMD-compatible Hatari executable"),
                            ("firmware", "source tree produced by build.py"),
                            ("tos", "privately supplied TOS 1.00 ROM"),
                            ("bench", "atari-1040st checkout containing the remote codec"),
                            ("disk", "six-file VS Studio release floppy image"),
                            ("accessory", "GEMCTL.ACC with the crash query"),
                            ("reference", "native 640x200 physical A: directory screenshot"),
                            ("work", "new results directory")):
        parser.add_argument("--" + name, required=True, type=lambda p: Path(p).resolve(), help=help_text)
    parser.add_argument("--peer-ssh", help="exercise a second observer using this machine's authenticated SSH name")
    parser.add_argument("--directory-mouse", choices=("accessory", "ikbd"), default="accessory",
                        help="drive directory gestures through GEM Remote or Hatari's emulated mouse")
    floppy = parser.add_mutually_exclusive_group()
    floppy.add_argument("--empty-floppy-slots", action="store_true",
                        help="enable cartridge floppy emulation with A and B unassigned, leaving the disk in Hatari's drive A")
    floppy.add_argument("--cartridge-floppy", action="store_true",
                        help="mount the release disk read-only on cartridge drive A and leave Hatari's drive empty")
    gates = parser.add_mutually_exclusive_group()
    gates.add_argument("--child-exit", choices=("normal", "illegal"),
                       help="compare Pterm dispatches on a throwaway floppy with a controlled child program")
    gates.add_argument("--pico-watchdog-gate", action="store_true",
                       help="pause the emulated firmware and check watchdog recovery after a guest warm reset")
    gates.add_argument("--watchdog-gate", action="store_true", help="exercise systemd, relay and guest fault detection in this disposable emulator")
    parser.add_argument("--fast-forward", action="store_true", help="accelerate the guest relative to host clients")
    parser.add_argument("--studio-reference", type=Path, help="Tracks screenshot for release app launch and page check")
    parser.add_argument("--capture", choices=("video", "usb", "usb-immediate"), default="video",
                        help="observe video, fetch settled screens through USB, or fetch immediately after input")
    parser.add_argument("--rounds", type=int, default=10)
    args = parser.parse_args()
    if args.peer_ssh and not args.watchdog_gate:
        parser.error("--peer-ssh requires --watchdog-gate")
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    if args.child_exit and args.studio_reference:
        parser.error("the private child-exit disk replaces the Studio executable")
    if args.pico_watchdog_gate and args.studio_reference:
        parser.error("use a separate run for launching Studio after a cartridge reset")
    run(args)


if __name__ == "__main__":
    main()
