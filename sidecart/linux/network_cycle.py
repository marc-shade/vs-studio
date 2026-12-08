"""Exercise USB and TLS on the same EmuMD cartridge, including repeated GEM directory opens."""
import argparse
from contextlib import ExitStack, nullcontext
import importlib.util
from io import BytesIO
import json
import os
from pathlib import Path
import secrets
import shutil
import socket
import subprocess
import sys
import time
import tty

from PIL import Image
from sidecart.control import transact, wait_ready
from sidecart.gem_control import Desktop
from sidecart.ports import client
from sidecart.wifi import wifi_connection
from sidecart.linux.gem_cycle import investigate, sample, video_frame
from test_studio_hatari import stop


def prepare_flash(firmware, seed):
    spec = importlib.util.spec_from_file_location("md_settings", firmware / "tools/dev/md_settings.py")
    settings = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(settings)
    flash = bytearray(settings.set_values(seed.read_bytes(), {
        "GEMDRIVE_ENABLED": "true", "GEMDRIVE_DRIVE": "C", "GEMDRIVE_FOLDER": "/hd",
        "RTC_ENABLED": "true", "RTC_NTP_HOST": "10.0.2.2", "RTC_NTP_PORT": "41999",
        "FLOPPY_ENABLED": "false", "ACSI_ENABLED": "false",
    }))
    # EmuMD locates the global Booster settings immediately after its lookup table.
    global_sector = settings.LOOKUP + settings.SECTOR
    values = {name: offset for offset, name, _, _ in settings.entries(flash, global_sector)}
    for name, value in (("WIFI_MODE", b"1"), ("WIFI_SSID", b"EmuMD"),
                        ("WIFI_DHCP", b"true"), ("WIFI_DNS", b"10.0.2.3")):
        start = values[name] + settings.KEY + settings.TYPE
        flash[start:start + settings.VALUE] = value.ljust(settings.VALUE, b"\0")
    return flash


def active_header(frame, header):
    # The bench DESKTOP.INF permits GEM to position a new window in several places.
    # Match the entire known status text against the independent reference frame.
    display = frame.convert("L")
    width, height = display.size
    target = header.convert("L").tobytes()
    w, h = header.size
    raw = display.tobytes()
    row = target[:w]
    pos = raw.find(row)
    while pos >= 0:
        y, x = divmod(pos, width)
        if x + w <= width and y + h <= height and display.crop((x, y, x+w, y+h)).tobytes() == target:
            return x, y
        pos = raw.find(row, pos + 1)
    return None


def search_counts(fd, before, after):
    calls = []
    cursor = before
    while cursor < after:
        page = sample(fd, {"diag": 2, "after": cursor})
        if page["lost"] or page["through"] <= cursor:
            raise RuntimeError("directory dispatch history unavailable")
        calls.extend(call[1] for call in page["calls"][:after-cursor])
        cursor = page["through"]
    return calls.count(0x44e), calls.count(0x44f)


def wait_for_picture(fifo, work, pattern):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        picture = video_frame(fifo, work)
        location = active_header(picture, pattern)
        if location:
            return picture, location
        time.sleep(.12)
    raise TimeoutError("GEM did not paint the expected directory text")


def launch_studio(folder_desk, program_desk, network, fifo, work, folder_labels, disk_reference):
    folder_desk.send(["dclick 34 120"])
    picture, (x, y) = wait_for_picture(fifo, work, folder_labels)
    picture.save(work/"root-files.png")
    # The bench's alphabetized folder row begins AUTO, REMOTE, STUDIO2,
    # VSCTRL, VSSTUDIO. Use the visible text to place the folder gesture.
    folder_desk.send([f"dclick {x+306} {y-17}"])
    with Image.open(disk_reference) as disk:
        prg_name = disk.crop((355, 71, 422, 80))
    picture, (x, y) = wait_for_picture(fifo, work, prg_name)
    picture.save(work/"studio-directory.png")
    program_desk.send([f"dclick {x+34} {y-17}"])
    state = wait_ready(network)
    if state["page"] != "Tracks":
        raise RuntimeError(f"Studio launched on {state['page']}")


def check_studio(master, network, codec, fifo, work, folder_labels, disk_reference, dwell, record, midi=None):
    usb, wlan = Desktop(master, codec), Desktop(network, codec)
    launch_studio(wlan, usb, network, fifo, work, folder_labels, disk_reference)
    for port, op, page in ((master, "A", "Arrange"), (network, "T", "Tracks")):
        if transact(port, op, (), None)["page"] != page:
            raise RuntimeError(f"Studio did not switch to {page}")
    playback = midi.playback(master, network, fifo, record) if midi else nullcontext()
    with playback as check_clock:
        # Only the production relay sends Wi-Fi traffic between these transitions.
        until = time.monotonic() + dwell
        while time.monotonic() < until:
            wake = min(until, time.monotonic() + 135)
            while time.monotonic() < wake:
                time.sleep(min(15, max(0, wake - time.monotonic())))
                if transact(master, "S", (), 6)["page"] != "Tracks":
                    raise ValueError("Studio stopped responding on USB during Wi-Fi idle")
                record("studio_usb_state", page="Tracks")
                if check_clock:
                    check_clock()
            if transact(network, "A", (), 6)["page"] != "Arrange":
                raise RuntimeError("Wi-Fi relay lost Studio during idle")
            if transact(master, "T", (), 6)["page"] != "Tracks":
                raise RuntimeError("USB lost Studio after a remote page change")
            record("studio_idle_recovered")
    response = transact(network, "K", [ord("q")], None)
    if response.get("prompt") == "exit":
        transact(master, "K", [ord("y")], None)
    if wlan.send(["crash"])[1].get("crash") != {"present": False}:
        raise RuntimeError("GEM returned with a crash record after Studio")
    print("PASS visible root icons, C hard-drive Studio launch, USB Arrange, Wi-Fi Tracks and return to GEM")


def interrupted_request(master, endpoint, codec):
    # The operator loses the connection after the cartridge accepts a batch.
    # Retry the same token on USB, then ask again over a fresh TLS session.
    session = secrets.token_hex(4)
    seq = secrets.randbelow(999999999) + 1
    token = session + f"{seq:08x}"
    batch = codec.make_batch(session, seq, ["wait 500"])
    request = {"gem": token, "cmd": batch.hex()}
    before = sample(master, {"diag": 1})["gem"]["stored"]
    with wifi_connection(endpoint) as tls:
        tls.sendall(json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n")
        deadline = time.monotonic() + 5
        while sample(master, {"diag": 1})["gem"]["id"] != token:
            if time.monotonic() >= deadline:
                raise RuntimeError("GEM request did not reach the cartridge before disconnect")
    saved = Desktop(master, codec).exchange(request)
    ack = codec.parse_ack(saved)
    if not ack or not ack["ok"] or (ack["session"], ack["seq"]) != (session, seq):
        raise RuntimeError("USB retry did not receive the original GEM acknowledgement")
    with wifi_connection(endpoint) as tls:
        if Desktop(tls, codec).exchange(request) != saved:
            raise RuntimeError("TLS reconnect lost the acknowledged GEM batch")
    if sample(master, {"diag": 1})["gem"]["stored"] != before + 1:
        raise RuntimeError("connection handover submitted the GEM batch more than once")


def check_menu_capture(usb, wlan, fifo, work, record):
    import stprobe

    # Only the menu overlaps this part of the empty desktop. Keep the pointer,
    # the menu bar and the hard-disk icon outside the comparison.
    area = (70, 13, 193, 55)
    usb.send(["click 36 122 l"])
    original = video_frame(fifo, work).crop(area).tobytes()
    for name, opener, reader in (("usb", wlan, usb), ("wifi", usb, wlan)):
        opener.send(["move 84 4"])
        deadline = time.monotonic() + 5
        while True:
            video = video_frame(fifo, work)
            menu = video.crop(area)
            if menu.tobytes() != original and len(menu.getcolors() or []) >= 2:
                break
            if time.monotonic() >= deadline:
                raise RuntimeError("File menu did not appear in Hatari video")
        video.save(work / f"{name}-menu-video.png")
        record("file_menu_open", reader=name)
        token, _ = reader.send(["shot"])
        raw = reader.fetch(token, "screen", 32034)
        with Image.open(BytesIO(stprobe.degas_to_png(raw, native=True))) as screen:
            screen.save(work / f"{name}-menu-accessory.png")
            if screen.size != video.size or screen.convert("RGB").crop(area).tobytes() != menu.tobytes():
                raise RuntimeError("captured menu pixels differ from Hatari video")
        if reader.send(["hello"])[1]["rez"] != 1:
            raise RuntimeError("guest stopped answering in ST Medium")
        opener.send(["click 540 170 l"])
        deadline = time.monotonic() + 5
        while video_frame(fifo, work).crop(area).tobytes() != original:
            if time.monotonic() >= deadline:
                raise RuntimeError("File menu remained on screen after dismissal")
        if reader.send(["crash"])[1]["crash"] != {"present": False}:
            raise RuntimeError("new TOS exception after menu capture")
        record("menu_capture_and_close", reader=name, bytes=len(raw))
    print("PASS USB and TLS captured the open File menu, matched Hatari video and dismissed it remotely")


def check_wifi_only(guest, endpoint, codec, fifo, work, folder_labels, disk_reference, rounds, record):
    record("wifi_only_start", pid=guest.pid, port=endpoint[1])
    deadline = time.monotonic() + 110
    last_error = None
    while time.monotonic() < deadline:
        if guest.poll() is not None:
            raise RuntimeError(f"Hatari exited {guest.returncode} during Wi-Fi boot")
        try:
            with wifi_connection(endpoint, timeout=3) as tls:
                state = sample(tls, {"diag": 1})
                if state["gem"]["polls"]["opens"] >= 2:
                    record("wifi_boot", pid=guest.pid, protocol=tls.version(), cipher=tls.cipher()[0])
                    break
        except OSError as error:
            last_error = error
        time.sleep(.25)
    else:
        raise TimeoutError("GEM did not start polling over Wi-Fi") from last_error

    with wifi_connection(endpoint) as tls:
        desk = Desktop(tls, codec)
        if desk.send(["crash"])[1].get("crash") != {"present": False}:
            raise RuntimeError("cold boot began with a TOS crash record")
        launch_studio(desk, desk, tls, fifo, work, folder_labels, disk_reference)
        record("wifi_studio_launch", page="Tracks")

    for index in range(1, rounds + 1):
        for op, page in (("A", "Arrange"), ("T", "Tracks")):
            with wifi_connection(endpoint) as tls:
                reply = transact(tls, op, (), 6)
                if reply["result"] != "ok" or reply["page"] != page:
                    raise RuntimeError(f"Studio failed to select {page} after Wi-Fi reconnect")
                record("wifi_studio_reconnect", index=index, page=page, id=reply["id"])

    with wifi_connection(endpoint) as tls:
        reply = transact(tls, "K", [ord("q")], 6)
        if reply.get("prompt") == "exit":
            transact(tls, "K", [ord("y")], 6)
        if Desktop(tls, codec).send(["crash"])[1].get("crash") != {"present": False}:
            raise RuntimeError("GEM returned with a TOS crash record")
    record("pass_wifi_only", rounds=rounds)
    print("PASS Wi-Fi cold boot without a USB endpoint, GEM launch, Studio reconnects and clean return to GEM")


def exercise(args):
    sys.path.insert(0, str(args.bench / "scripts"))
    import remote

    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    sd = work / "sd"
    shutil.copytree(args.drive, sd / "hd")
    (sd / "floppies").mkdir()
    key = secrets.token_bytes(32)
    flash = work / "flash.bin"
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    home = work / "home"
    home.mkdir()
    fifo = work / "hatari.fifo"
    entries = len(list(args.drive.iterdir()))
    with Image.open(args.reference) as image:
        # From C-1.png in the prior four-open comparison with the bench DESKTOP.INF.
        header = image.crop((120, 75, 410, 85))
        folder_labels = image.crop((135, 119, 383, 128))
    with ExitStack() as stack:
        key_path = sd / "VSNET.KEY"
        with os.fdopen(os.open(key_path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as stream:
            stack.callback(key_path.unlink)
            stream.write(key.hex())
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home/"config"),
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
        if args.wifi_only:
            env.pop("VS_EMUMD_PTY", None)
        else:
            master, slave = os.openpty()
            stack.callback(os.close, master)
            stack.callback(os.close, slave)
            tty.setraw(slave)
            env["VS_EMUMD_PTY"] = os.ttyname(slave)
        env.pop("VS_STUDIO_WIFI_PSK", None)
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        old_key = os.environ.get("VS_STUDIO_WIFI_PSK")
        os.environ["VS_STUDIO_WIFI_PSK"] = key.hex()
        if old_key is None:
            stack.callback(os.environ.pop, "VS_STUDIO_WIFI_PSK", None)
        else:
            stack.callback(os.environ.__setitem__, "VS_STUDIO_WIFI_PSK", old_key)
        log = stack.enter_context((work/"hatari.log").open("w"))
        events = stack.enter_context((work/"events.jsonl").open("w"))
        def record(event, **fields):
            print(json.dumps(dict(time=time.time(), event=event, **fields)), file=events, flush=True)
        command = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
                   "--tos", args.tos, "--harddrive", "none", "--disk-a", args.disk,
                   "--protect-floppy", "on", "--sound", "off", "--borders", "off",
                   "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
                   "--confirm-quit", "off", "--md-sd", sd, "--md-firmware",
                   args.firmware/"build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
                   "--md-option", f"wifi_forward=tcp:{port}:41680", "--cmd-fifo", fifo]
        if args.offline:
            command.extend(["--md-option", "wifi=nonet"])
        midi = None
        if args.studio_midi:
            from sidecart.linux.studio_midi import RecorderBench
            midi = RecorderBench(work)
            command.extend(midi.attach(stack))
        guest = subprocess.Popen(command, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, guest)
        if args.wifi_only:
            try:
                check_wifi_only(guest, ("127.0.0.1", port), remote, fifo, work,
                                folder_labels, args.studio_reference, args.rounds, record)
            except Exception as error:
                record("failure", error=str(error))
                raise
            return
        deadline = time.monotonic() + 110
        while time.monotonic() < deadline:
            if guest.poll() is not None:
                raise RuntimeError(f"Hatari exited {guest.returncode} during boot")
            if (sd/"hd/VSCTRL/READY.VS1").exists():
                try:
                    state = sample(master, {"diag": 1})
                except TimeoutError:
                    continue
                if state["gem"]["polls"]["opens"] >= 2:
                    break
            time.sleep(.25)
        else:
            raise TimeoutError("GEM did not start polling the cartridge")
        desk = Desktop(master, remote)
        clean = {"present": False}
        if desk.send(["crash"])[1]["crash"] != clean:
            raise RuntimeError("cold boot began with a TOS fault record")
        record("boot", pid=guest.pid, endpoint=port, root_entries=entries)
        if args.menu_screen:
            try:
                with wifi_connection(("127.0.0.1", port)) as tls:
                    check_menu_capture(desk, Desktop(tls, remote), fifo, work, record)
            except (OSError, RuntimeError, ValueError) as error:
                record("failure", error=str(error))
                raise
            return
        if args.offline:
            try:
                with wifi_connection(("127.0.0.1", port), timeout=2):
                    raise RuntimeError("unexpected TLS session with the emulated access point absent")
            except OSError as error:
                record("offline_connection", error=type(error).__name__)
            before = sample(master, {"diag": 1})
            desk.send(["dclick 34 120"])
            picture, _ = wait_for_picture(fifo, work, folder_labels)
            picture.save(work/"offline-directory.png")
            after = sample(master, {"diag": 1})
            if search_counts(master, before["drive_seq"], after["drive_seq"]) != (1, entries):
                raise RuntimeError("C search failed with Wi-Fi offline")
            if desk.send(["crash"])[1]["crash"] != clean:
                raise RuntimeError("TOS fault during offline fallback")
            record("pass_offline", entries=entries)
            print(f"PASS GEM via USB and all {entries} C entries with Wi-Fi unavailable")
            return
        started = time.monotonic()
        index = 0
        try:
            interrupted_request(master, ("127.0.0.1", port), remote)
            record("recovered_same_request")
            while index < args.rounds or time.monotonic() - started < args.seconds:
                index += 1
                with wifi_connection(("127.0.0.1", port)) as tls:
                    wlan = Desktop(tls, remote)
                    opener, closer = (wlan, desk) if index % 2 else (desk, wlan)
                    first = sample(master, {"diag": 1})
                    opener.send(["dclick 34 120"])
                    end = time.monotonic() + 10
                    while time.monotonic() < end:
                        picture = video_frame(fifo, work)
                        location = active_header(picture, header)
                        if location:
                            break
                        time.sleep(.12)
                    else:
                        raise RuntimeError(f"C directory header missing in round {index}")
                    last = sample(tls, {"diag": 1})
                    searches = search_counts(master, first["drive_seq"], last["drive_seq"])
                    if searches != (1, entries):
                        raise ValueError(f"directory enumeration in round {index}: {searches}")
                    if index == 1 or index % 20 == 0:
                        picture.save(work/"latest-directory.png")
                        token, _ = opener.send(["shot"])
                        left = opener.fetch(token, "screen", 32034)
                        if closer.fetch(token, "screen", 32034) != left:
                            raise ValueError("transports returned different GEM framebuffers")
                    x, y = location
                    closer.send([f"click {x+4} {y-6} l"])
                    end = time.monotonic() + 10
                    while active_header(video_frame(fifo, work), header):
                        if time.monotonic() >= end:
                            raise RuntimeError("GEM did not close C")
                        time.sleep(.12)
                    if closer.send(["crash"])[1]["crash"] != clean:
                        raise RuntimeError("new TOS fault record")
                    record("round", index=index, opener="wifi" if index%2 else "usb",
                           first=searches[0], next=searches[1], polls=last["gem"]["polls"]["opens"])
            if args.studio_reference:
                # Launch a normal operator relay on its own fresh TLS connection.
                directory = work / "relay-link"
                relay_log = stack.enter_context((work/"relay-console.log").open("w"))
                relay = subprocess.Popen([sys.executable, "-m", "sidecart.relay", "--wifi",
                                          f"127.0.0.1:{port}", "--directory", directory,
                                          "--debug-log", work/"relay.jsonl"], stdout=relay_log, stderr=relay_log)
                stack.callback(stop, relay)
                deadline = time.monotonic() + 10
                while not (directory/"output").is_fifo():
                    if relay.poll() is not None or time.monotonic() >= deadline:
                        raise RuntimeError("operator relay did not start")
                    time.sleep(.05)
                with client(directory) as network:
                    check_studio(master, network, remote, fifo, work, folder_labels,
                                 args.studio_reference, args.studio_seconds, record, midi)
                relay.terminate()
                if relay.wait(timeout=5) or directory.exists():
                    raise RuntimeError("operator relay failed to close cleanly")
                record("studio_returned_to_gem")
            print(f"PASS {index} directory cycles, TLS reconnects, dual-transport GEM input and TOS crash checks")
            record("pass", rounds=index, elapsed_seconds=time.monotonic()-started)
        except Exception as error:
            record("failure", index=index, error=str(error))
            if guest.poll() is None:
                investigate(master, fifo, work, record)
            raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for option in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work", "reference"):
        parser.add_argument("--" + option, type=lambda p: Path(p).resolve(), required=True)
    transports = parser.add_mutually_exclusive_group()
    transports.add_argument("--menu-screen", action="store_true", help="compare a dropped File menu over USB and Wi-Fi with Hatari video")
    transports.add_argument("--offline", action="store_true", help="run the USB fallback check with the emulated access point absent")
    transports.add_argument("--wifi-only", action="store_true", help="boot and operate GEM and Studio on Wi-Fi with USB disconnected")
    parser.add_argument("--studio-reference", type=Path, help="six-file A directory screenshot for a C Studio launch comparison")
    parser.add_argument("--studio-midi", action="store_true", help="exercise recorder transport and mixer feedback through Hatari MIDI")
    parser.add_argument("--studio-seconds", type=int, default=0, help="keep Studio open on USB and one relay TLS session")
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--seconds", type=int, default=0, help="minimum elapsed time in one guest boot")
    opts = parser.parse_args()
    if opts.rounds < 1 or opts.seconds < 0:
        parser.error("rounds must be positive and seconds nonnegative")
    if opts.offline and (opts.studio_reference or opts.seconds):
        parser.error("offline fallback runs a single USB check")
    if opts.menu_screen and (opts.studio_reference or opts.seconds):
        parser.error("menu-screen runs the desktop capture and dismissal check on both transports")
    if opts.studio_seconds < 0 or (opts.studio_seconds and not opts.studio_reference):
        parser.error("Studio dwell requires --studio-reference and nonnegative seconds")
    if opts.studio_midi and not opts.studio_reference:
        parser.error("--studio-midi requires --studio-reference")
    if opts.wifi_only and (not opts.studio_reference or opts.seconds or opts.studio_seconds or opts.studio_midi):
        parser.error("--wifi-only runs a cold boot and reconnect check and requires --studio-reference")
    exercise(opts)
