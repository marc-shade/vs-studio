"""Pause a private Hatari and its Pico before probing the only connected relay."""
import argparse
from contextlib import ExitStack
import json
import multiprocessing
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

from ..debug_log import DebugLog
from ..relay import serve_wifi
from ..wifi import WifiTarget
from .check_signal import stop_relay
from .private_guest import boot
from .test_supervision import wait_for


def run_wifi(tls, work):
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    log = DebugLog(work / "radio.jsonl")
    try:
        serve_wifi(tls, WifiTarget(tls.getpeername()), work / "link", log, False, None)
    finally:
        log.close()


def emulator_handle(work):
    # hatari-stop only pauses the 68000. The Pico keeps answering in a
    # different thread. Select only this test's direct child, by exact argv,
    # and hold its pidfd so a reused process number can never be signalled.
    cmd = json.loads((work / "command.json").read_text())
    expected = b"\0".join(os.fsencode(arg) for arg in cmd) + b"\0"
    for child in Path("/proc/thread-self/children").read_text().split():
        if (Path("/proc") / child / "cmdline").read_bytes() == expected:
            return os.pidfd_open(int(child))
    raise RuntimeError("private Hatari child not found")


def run(args):
    work = args.work
    wifi = work / "link"
    log = work / "radio.jsonl"

    def check_volume(root):
        if not (root / "GEMCTL.ACC").is_file():
            raise ValueError("need a desktop accessory")

    def events():
        return [json.loads(line) for line in log.read_bytes().splitlines(keepends=True)
                if line.endswith(b"\n")]

    with boot(args, check_volume) as (_, tls, _), ExitStack() as stack:
        guest = emulator_handle(work)
        stack.callback(os.close, guest)
        radio = multiprocessing.get_context("fork").Process(target=run_wifi, args=(tls, work))
        radio.start()
        stack.callback(stop_relay, radio)
        tls.close()
        wait_for(lambda: (wifi / "output").is_fifo(), 6, "no Wi-Fi relay pipes")
        cmd = [sys.executable, "-B", Path(__file__).resolve().parents[1] / "gem_control.py",
               "--bench", args.bench, "--links", work / "absent-usb", wifi, "move", "400", "127"]
        signal.pidfd_send_signal(guest, signal.SIGSTOP)
        started = time.monotonic()
        try:
            with subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as process:
                try:
                    wait_for(lambda: any(r["event"] == "wifi_lost" for r in events()), 9,
                             "relay never detected the paused guest")
                finally:
                    signal.pidfd_send_signal(guest, signal.SIGCONT)
                out, err = process.communicate(timeout=18)
        finally:
            signal.pidfd_send_signal(guest, signal.SIGCONT)
        took = time.monotonic() - started
        wait_for(lambda: any(r["event"] == "wifi_reconnected" for r in events()), 16,
                 "real Pico emulator did not complete the next TLS handshake")
        rows = events()
        stages = [r["event"] for r in rows if r["event"] in
                  ("wifi_unresponsive", "wifi_lost", "wifi_retry", "wifi_reconnected")]
        print("client seconds", round(took, 3), "exit", process.returncode, err.strip(), out.strip())
        print("relay transitions", stages)
        (work / "command-result.json").write_text(json.dumps(
            dict(seconds=took, code=process.returncode, stderr=err, stdout=out, stages=stages)) + "\n")
        if process.returncode or f"Selected relay {wifi}\n" not in err:
            raise RuntimeError("paired client gave up before the first relay reconnect")
        reply = json.loads(out)
        if (reply["ok"], reply["x"], reply["y"], reply["rez"]) != (True, 400, 127, 1):
            raise ValueError("wrong pointer acknowledgement")
        connected = next(i for i, r in enumerate(rows) if r["event"] == "wifi_reconnected")
        moves = [(i, r["id"]) for i, r in enumerate(rows)
                 if r["event"] == "wifi_tx" and r.get("channel") == "gem"]
        if len({tok for _, tok in moves}) != 1 or moves[0][0] <= connected:
            raise ValueError(f"input before selection or multiple actions: {moves}")
        print("PASS one move only after Wi-Fi relay replacement with absent USB")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("bench", "work", "drive", "disk", "hatari", "tos", "seed", "firmware"):
        parser.add_argument("--" + flag, required=True, type=lambda path: Path(path).resolve())
    run(parser.parse_args())
