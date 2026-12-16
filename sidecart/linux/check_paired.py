"""Exercise both production CLIs and relay processes with one private emulated Atari."""
import argparse
from contextlib import ExitStack
import json
import multiprocessing
import os
from pathlib import Path
import signal
import subprocess
import sys

from PIL import Image

from ..ports import client
from .check_signal import run_relay, stop_relay
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def start_relay(fd, work, stack):
    work.mkdir()
    process = multiprocessing.get_context("fork").Process(target=run_relay, args=(fd, work))
    process.start()
    stack.callback(stop_relay, process)
    link = work / "link"
    wait_for(lambda: (link / "output").is_fifo(), 6, "relay did not publish its pipes")
    return link, process


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"
    here = Path(__file__).resolve().parents[1]
    gem = [sys.executable, "-B", here / "gem_control.py", "--bench", args.bench]
    studio = [sys.executable, "-B", here / "control.py"]

    def volume(root):
        if not (root / "VSSTUDIO/VSTUDIO.PRG").is_file():
            raise ValueError("missing Studio in the emulator disk copy")

    with boot(args, volume) as (master, tls, _), ExitStack() as stack:
        usb, _ = start_relay(master, work / "usb", stack)
        wifi, wireless = start_relay(tls, work / "wifi", stack)
        events = stack.enter_context((work / "selection.jsonl").open("x"))

        def invoke(tool, order, target, *command):
            result = subprocess.run([*tool, "--links", *order, *map(str, command)],
                                    capture_output=True, text=True, timeout=42)
            print(json.dumps(dict(command=command, code=result.returncode, out=result.stdout,
                                  err=result.stderr)), file=events, flush=True)
            if target is None:
                if not result.returncode or "in use" not in result.stderr or "Selected" in result.stderr:
                    raise ValueError(f"busy peer was not respected: {result}")
                return None
            if result.returncode or f"Selected relay {target}\n" not in result.stderr:
                raise RuntimeError(f"wrong relay or unsuccessful transaction: {result}")
            return json.loads(result.stdout)

        both, reverse = (usb, wifi), (wifi, usb)
        initial = invoke(gem, both, usb, "status")
        with client(wifi):
            invoke(gem, both, None, "status")
        with client(usb):
            invoke(gem, reverse, None, "status")
        os.kill(wireless.pid, signal.SIGSTOP)
        try:
            fallback = invoke(gem, reverse, usb, "status")
        finally:
            os.kill(wireless.pid, signal.SIGCONT)
        if initial["session"] == fallback["session"] or fallback["rez"] != 1:
            raise ValueError("no fresh GEM acknowledgement after relay pause")
        invoke(gem, reverse, wifi, "dclick", 34, 120)
        with Image.open(args.reference) as directory, Image.open(args.studio_reference) as app:
            _, (x, y) = wait_for_picture(fifo, work, directory.crop((135, 119, 383, 128)))
            invoke(gem, both, usb, "dclick", x + 306, y - 17)
            _, (x, y) = wait_for_picture(fifo, work, app.crop((355, 71, 422, 80)))
        if invoke(gem, reverse, wifi, "launch-studio", x + 34, y - 17)["studio"]["page"] != "Tracks":
            raise ValueError("GEM failed to launch Studio")
        if invoke(studio, both, usb, "arrange")["page"] != "Arrange":
            raise ValueError("Studio did not change to Arrange")
        if invoke(studio, reverse, wifi, "tracks")["page"] != "Tracks":
            raise ValueError("Studio did not change to Tracks")
        if invoke(studio, (work / "missing", usb), usb, "key", "q").get("prompt") == "exit":
            invoke(studio, reverse, wifi, "key", "y")
        if invoke(gem, both, usb, "crash")["crash"] != {"present": False}:
            raise ValueError("TOS reported a fault")
        # Disconnect after delivery and before the acknowledgement. Only the
        # original link may have sent the move, even though USB is healthy.
        action = "move 407 117"
        process = subprocess.Popen([*gem, "--links", *reverse, "batch", "wait 1500", action],
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        try:
            path = work / "sd/hd/REMOTE/CMD.TXT"
            wait_for(lambda: path.exists() and action in path.read_text(), 5, "no movement request")
            wireless.terminate()
            out, err = process.communicate(timeout=8)
            if not process.returncode or out or f"Selected relay {wifi}" not in err:
                raise ValueError(f"unexpected result after lost acknowledgement: {out} {err}")
        finally:
            if process.poll() is None:
                process.terminate()
                process.wait(timeout=5)
        ack = work / "sd/hd/REMOTE/ACK.TXT"
        wait_for(lambda: ack.is_file() and "ok 407 117" in ack.read_text(), 6, "Atari did not finish move")
        restored = invoke(gem, reverse, usb, "status")
        if (restored["x"], restored["y"]) != (407, 117):
            raise ValueError("new client did not observe the original action")
        for name in ("usb", "wifi"):
            tokens = {r["id"] for line in (work / name / "relay.jsonl").read_text().splitlines()
                      if (r := json.loads(line)).get("event") == name + "_tx" and action in r.get("rc1", "")}
            if len(tokens) != (1 if name == "wifi" else 0):
                raise ValueError(f"unexpected actions on {name}: {tokens}")
        print("PASS two live relays, both locks, missing and stopped primary, GEM and Studio page changes,",
              "lost acknowledgement without cross-link replay and fresh USB status")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work",
                 "reference", "studio-reference"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    run(parser.parse_args())
