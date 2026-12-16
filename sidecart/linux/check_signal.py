"""Boot a private Hatari desktop and check explicit signal reads through the USB relay."""
import argparse
from contextlib import ExitStack
import json
import multiprocessing
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import sys
import time
import tty

from ..gem_control import Desktop, read_signal
from .gem_cycle import sample
from .network_cycle import prepare_flash
from .test_supervision import relay_process, wait_for
from test_studio_hatari import stop


def run_relay(master, directory):
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    relay_process(master, directory)


def stop_relay(process):
    process.terminate()
    process.join(4)
    if process.is_alive():
        process.kill()
        process.join()
    if process.exitcode:
        raise RuntimeError(f"USB relay exited {process.exitcode}")


def check_pending(master, bench, events):
    """Exercise the pending-command guard before handing the PTY to the relay."""
    sys.path.insert(0, str(bench / "scripts"))
    import remote

    session = secrets.token_hex(4)
    seq = secrets.randbelow(999999999) + 1
    batch = remote.make_batch(session, seq, ["wait 500"])
    request = {"gem": session + f"{seq:08x}", "cmd": batch.hex()}
    line = json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n"
    if os.write(master, line) != len(line):
        raise OSError("short GEM request")
    busy = read_signal(master)
    if busy["source"] != "emumd" or busy["result"] != "busy" or busy["sample_ms"] != 0:
        raise ValueError(f"radio query during an outstanding GEM command {busy}")
    result = remote.parse_ack(Desktop(master, remote).exchange(request))
    if not result or not result["ok"] or (result["session"], result["seq"]) != (session, seq):
        raise ValueError("outstanding GEM command lost")
    print(json.dumps(dict(action="pending", response=busy, ack=result)), file=events, flush=True)


def check_client(args, env, events):
    link = args.work / "link"

    def invoke(action, code=0):
        cmd = [sys.executable, "-B", "-m", "sidecart.gem_control", "--link", link]
        if action != "signal":
            cmd.extend(["--bench", args.bench])
        proc = subprocess.run([*cmd, action], env=env, capture_output=True, text=True,
                              timeout=14, cwd=Path(__file__).resolve().parents[2])
        if proc.returncode != code:
            raise RuntimeError(f"{action} exited {proc.returncode}: {proc.stdout} {proc.stderr}")
        data = json.loads(proc.stdout)
        print(json.dumps(dict(action=action, code=code, response=data)), file=events, flush=True)
        return data

    def reading(result):
        reply = invoke("signal", 0 if result == "ok" else 2)
        if reply["source"] != "emumd" or reply["result"] != result:
            raise ValueError(f"unexpected measurement {reply}")
        if result == "ok":
            if (reply["rssi_dbm"], reply["quality"]) != (args.rssi, args.quality):
                raise ValueError(f"wrong signal or label {reply}")
        elif reply["rssi_dbm"] is not None or reply["quality"] is not None:
            raise ValueError(f"invalid measurement exposed as signal {reply}")
        if result == "cooldown":
            if not 0 < reply["retry_ms"] <= 5000:
                raise ValueError(f"missing retry delay {reply}")
        elif reply["retry_ms"] != 0:
            raise ValueError(f"unexpected retry delay {reply}")
        return reply

    before = invoke("status")
    if not before.get("ok") or before["rez"] != 1:
        raise ValueError(f"GEM was not ready {before}")
    expected = "offline" if args.offline else "ok" if -127 <= args.rssi < 0 else "unavailable"
    first = reading(expected)
    second = reading("offline" if args.offline else "cooldown")
    if not args.offline:
        time.sleep(second["retry_ms"] / 1000 + .3)
    last = reading(expected)
    if len({r["signal"] for r in (first, second, last)}) != 3 or last["ms"] <= first["ms"]:
        raise ValueError("readings were not distinct")
    after = invoke("status")
    if not after.get("ok") or any(before[k] != after[k] for k in ("x", "y", "rez", "version")):
        raise ValueError(f"desktop changed during the signal check {after}")
    if invoke("crash").get("crash") != {"present": False}:
        raise ValueError("TOS has a saved exception")
    return first


def exercise(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    sd = work / "sd"
    shutil.copytree(args.drive, sd / "hd")
    (sd / "floppies").mkdir()
    home = work / "home"
    home.mkdir()
    flash = work / "flash.bin"
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    with ExitStack() as stack:
        master, slave = os.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                   VS_EMUMD_PTY=os.ttyname(slave), SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
        for name in ("VS_STUDIO_WIFI_PSK", "VS_STUDIO_WIFI_PSK_FILE"):
            env.pop(name, None)
        key = sd / "VSNET.KEY"
        with os.fdopen(os.open(key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as out:
            stack.callback(key.unlink)
            out.write(secrets.token_hex(32))
        log = stack.enter_context((work / "hatari.log").open("x"))
        events = stack.enter_context((work / "events.jsonl").open("x"))
        option = "wifi=nonet" if args.offline else f"wifi_rssi={args.rssi}"
        command = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
                   "--tos", args.tos, "--harddrive", "none", "--disk-a", "none",
                   "--protect-floppy", "on", "--sound", "off", "--borders", "off",
                   "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
                   "--confirm-quit", "off", "--md-sd", sd, "--md-firmware",
                   args.firmware / "build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
                   "--md-option", option, "--cmd-fifo", work / "hatari.fifo"]
        (work / "command.json").write_text(json.dumps(list(map(str, command))))
        guest = subprocess.Popen(command, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, guest)

        def ready():
            if guest.poll() is not None:
                raise RuntimeError(f"Hatari exited {guest.returncode} during boot")
            if not (sd / "hd/VSCTRL/READY.VS1").exists():
                return False
            try:
                return sample(master, {"diag": 1})["gem"]["polls"]["opens"] >= 2
            except TimeoutError:
                return False

        wait_for(ready, 110, "GEM did not start polling")
        if not args.offline:
            check_pending(master, args.bench, events)
        relay = multiprocessing.get_context("fork").Process(target=run_relay, args=(master, work))
        relay.start()
        stack.callback(stop_relay, relay)
        wait_for(lambda: (work / "link/output").is_fifo(), 5, "no USB relay")
        first = check_client(args, env, events)
    with (work / "relay.jsonl").open() as records:
        sent = [r["id"] for r in map(json.loads, records)
                if r.get("channel") == "signal" and r["event"] == "usb_tx"]
    if len(sent) != 3 or len(set(sent)) != 3 or first["signal"] != sent[0]:
        raise RuntimeError("unexpected or repeated radio requests in USB trace")
    print("PASS Hatari", option, first["result"], first["quality"], "three relay requests, GEM responsive")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "bench", "drive", "firmware", "seed", "work"):
        parser.add_argument("--" + name, type=Path, required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--rssi", type=int, help="EmuMD input in dBm, 0 exercises an unavailable reading")
    mode.add_argument("--offline", action="store_true")
    parser.add_argument("--quality", help="expected Drives label when a signal can be measured")
    options = parser.parse_args()
    if bool(options.quality) != (not options.offline and -127 <= options.rssi < 0):
        parser.error("supply --quality only for a valid signal")
    for name, value in vars(options).items():
        if isinstance(value, Path):
            setattr(options, name, value.resolve())
    exercise(options)
