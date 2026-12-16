"""Exercise delayed inputs after later commands in Hatari, including real MIDI output."""
import argparse
from contextlib import ExitStack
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

from ..control import transact
from ..gem_control import Desktop
from ..wifi import wifi_connection
from .gem_cycle import sample
from .network_cycle import launch_studio, prepare_flash
from .studio_midi import RecorderBench
from .test_supervision import wait_for
from test_studio_hatari import stop
from virtual_vs_midi import MidiStream


def exercise_delivery(usb, net, codec, args, recorder, record):
    first, other = (usb, net) if args.first_usb else (net, usb)
    a, b = Desktop(first, codec), Desktop(other, codec)
    work = args.work
    fifo = work / "hatari.fifo"
    errors = []

    def check(ok, event, **values):
        record(event, ok=ok, **values)
        if not ok:
            errors.append(event)

    def stored(channel):
        return sample(usb, {"diag": 1})[channel]["stored"]

    token, moved = a.send(["move 407 117"])
    if (moved["x"], moved["y"]) != (407, 117):
        raise ValueError("initial move did not reach GEM")
    original = codec.make_batch(moved["session"], moved["seq"], ["move 407 117"])
    b.send(["move 319 99"])
    before = stored("gem")
    try:
        a.exchange({"gem": token, "cmd": original.hex()})
    except RuntimeError as exc:
        if str(exc) != "GEM bridge returned retired":
            raise
    delta = stored("gem") - before
    state = b.send(["hello"])[1]
    check(delta == 0 and (state["x"], state["y"]) == (319, 99),
          "late_gem_move", stores=delta, x=state["x"], y=state["y"])

    with Image.open(args.reference) as root:
        labels = root.crop((135, 119, 383, 128))
    launch_studio(a, b, net, fifo, work, labels, args.studio_reference)
    recorder.cap(fifo, 100)
    # Lose the result of a change of page after the application acknowledges it.
    page_id = secrets.token_hex(8)
    cmd = f'{{"v":1,"id":"{page_id}","op":"A"}}\n'.encode("ascii")
    if first is net:
        net.sendall(cmd)
    elif os.write(usb, cmd) != len(cmd):
        raise OSError("short serial write")
    result_file = work / "sd/hd/VSCTRL/REPLY.JSN"

    def committed():
        if result_file.is_file():
            data = result_file.read_bytes()
            if data.endswith(b"}\n"):
                value = json.loads(data)
                if value["id"] == page_id and value["result"] == "ok" and value["page"] == 1:
                    return value
        return None

    saved = wait_for(committed, 5, "Studio never committed its answer")
    for op in ("T", "K"):
        try:
            transact(other, op, [] if op == "T" else [ord("1")], 3)
        except RuntimeError as exc:
            if str(exc) != "cartridge reported 'in-use'":
                raise
        else:
            raise ValueError("fresh input displaced a pending caller")
    try:
        fresh = transact(other, "S", [], 3)
    except RuntimeError as exc:
        if str(exc) != "cartridge reported 'in-use'":
            raise
        fresh = None
    check(bool(fresh and fresh["page"] == "Arrange"), "studio_handoff", fresh=fresh)
    reply = transact(first, "A", [], 3, page_id)
    if reply != dict(saved, page="Arrange"):
        raise ValueError("prior Studio reply changed")
    if transact(other, "T", [], 3)["page"] != "Tracks":
        raise ValueError("return to mixer failed")
    if fresh:
        before = stored("studio")
        if transact(other, "A", [], 3, page_id) != reply or stored("studio") != before:
            raise ValueError("retained page change ran again")
        if transact(first, "S", [], 3)["page"] != "Tracks":
            raise ValueError("mixer changed on old acknowledgement")

    # Operate only the private virtual recorder. Inspect the recorder wire, not
    # just the page or echoed request ID, to establish the actual trim count.
    if transact(first, "C", [196, 17], 6)["result"] != "ok":
        raise ValueError("Play was refused")
    recorder.wait(lambda: recorder.recorder_out.read_bytes().count(b"\xf8") > 4, "no MIDI clock")
    recorder.panel.put(0)
    recorder.cap(fifo, 0)
    trim = transact(first, "K", [ord("+")], 6)
    if trim["result"] != "ok" or transact(other, "K", [ord("+")], 6, trim["id"]) != trim:
        raise ValueError("immediate retry failed")
    recorder.wait(lambda: b"\xb0\x07\x01" in recorder.atari_out.read_bytes(), "no level change")
    for query in ("I", "S"):
        if transact(other, query, [], 6)["page"] != "Tracks":
            raise ValueError("unexpected Studio page")
    before = stored("studio")
    try:
        transact(first, "K", [ord("+")], 6, trim["id"])
    except RuntimeError as exc:
        if str(exc) != "cartridge reported 'retired'":
            raise
    delta = stored("studio") - before
    if transact(other, "C", [252, 17], 6)["result"] != "ok":
        raise ValueError("Stop was refused")
    recorder.wait(lambda: b"\xfc" in recorder.recorder_out.read_bytes(), "recorder still running")
    packets = list(MidiStream().feed(recorder.atari_out.read_bytes()))
    levels = [p.hex(" ") for p in packets if p[:2] == b"\xb0\x07"]
    transport = [p.hex(" ") for p in packets if p[:2] == b"\xf0\x7f"]
    check(delta == 0 and levels == ["b0 07 01"], "late_trim", stores=delta, levels=levels)
    check(transport == ["f0 7f 10 06 03 f7", "f0 7f 10 06 01 f7"], "transport", mmc=transport)
    close = transact(first, "K", [ord("q")], 6)
    if close.get("prompt") == "exit":
        transact(other, "K", [ord("y")], 6)
    check(a.send(["crash"])[1]["crash"] == {"present": False}, "clean_return")
    if errors:
        raise AssertionError(", ".join(errors))
    print("PASS late GEM and Studio inputs, pending Studio recovery, one trim, Play, Stop and clean exit")


def exercise(args):
    sys.path.insert(0, str(args.bench / "scripts"))
    import remote

    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    sd = work / "sd"
    shutil.copytree(args.drive, sd / "hd")
    (sd / "floppies").mkdir()
    flash = work / "flash.bin"
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    home = work / "home"
    home.mkdir()
    with ExitStack() as stack:
        events = stack.enter_context((work / "events.jsonl").open("x"))

        def record(event, **values):
            print(json.dumps(dict(time=time.time(), event=event, **values)), file=events, flush=True)

        master, slave = os.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", VS_EMUMD_PTY=os.ttyname(slave))
        for name in ("VS_STUDIO_WIFI_PSK", "VS_STUDIO_WIFI_PSK_FILE"):
            env.pop(name, None)
        key_path = sd / "VSNET.KEY"
        with os.fdopen(os.open(key_path, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as f:
            stack.callback(key_path.unlink)
            original = os.environ.get("VS_STUDIO_WIFI_PSK")
            if original is None:
                stack.callback(os.environ.pop, "VS_STUDIO_WIFI_PSK", None)
            else:
                stack.callback(os.environ.__setitem__, "VS_STUDIO_WIFI_PSK", original)
            os.environ["VS_STUDIO_WIFI_PSK"] = secrets.token_hex(32)
            f.write(os.environ["VS_STUDIO_WIFI_PSK"])
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            endpoint = reserve.getsockname()
        log = stack.enter_context((work / "hatari.log").open("x"))
        recorder = RecorderBench(work)
        cmd = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
               "--tos", args.tos, "--harddrive", "none", "--disk-a", args.disk,
               "--protect-floppy", "on", "--sound", "off", "--borders", "off",
               "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
               "--confirm-quit", "off", "--md-sd", sd, "--md-firmware",
               args.firmware / "build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
               "--md-option", f"wifi_forward=tcp:{endpoint[1]}:41680", "--cmd-fifo", work / "hatari.fifo",
               *recorder.attach(stack)]
        (work / "command.json").write_text(json.dumps(list(map(str, cmd))))
        process = subprocess.Popen(cmd, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, process)

        def ready():
            if process.poll() is not None:
                raise RuntimeError(f"Hatari exited {process.returncode}")
            if not (sd / "hd/VSCTRL/READY.VS1").is_file():
                return False
            try:
                return sample(master, {"diag": 1})["gem"]["polls"]["opens"] >= 3
            except TimeoutError:
                return False

        wait_for(ready, 110, "GEM did not start polling")
        with wifi_connection(endpoint) as tls:
            exercise_delivery(master, tls, remote, args, recorder, record)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work", "reference", "studio-reference"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--first-usb", action="store_true")
    exercise(parser.parse_args())
