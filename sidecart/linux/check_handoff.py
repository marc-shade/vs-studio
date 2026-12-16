"""Exercise a lost GEM acknowledgement using real RC1 commands on a private Hatari ST."""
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
import tty

from ..gem_control import Desktop
from ..wifi import wifi_connection
from .gem_cycle import sample
from .network_cycle import prepare_flash
from .test_supervision import wait_for
from test_studio_hatari import stop


def reject(call, reason):
    try:
        call()
    except RuntimeError as exc:
        if str(exc) != f"GEM bridge returned {reason}":
            raise
    else:
        raise AssertionError(f"expected {reason}")


def check(master, endpoint, codec, root, first_usb):
    def status():
        return sample(master, {"diag": 1})["gem"]

    def batch(*commands):
        return {"gem": token, "cmd": codec.make_batch(session, seq, commands).hex()}

    usb = Desktop(master, codec)
    start = usb.send(["hello"])[1]
    x, y = start["x"], start["y"]
    if start["rez"] != 1 or (x, y) == (384, 115):
        raise ValueError(f"unexpected initial GEM position or resolution {start}")
    session = secrets.token_hex(4)
    seq = secrets.randbelow(999999999) + 1
    token = session + f"{seq:08x}"
    original = batch("wait 500", "move 384 115")
    wire = json.dumps(original, separators=(",", ":")).encode("ascii") + b"\n"
    before = status()["stored"]
    # Deliver once and leave the reply uncollected. A different transaction
    # gets no access while the guest is still processing the command.
    if first_usb:
        if os.write(master, wire) != len(wire):
            raise OSError("short USB write")
    else:
        with wifi_connection(endpoint) as tls:
            tls.sendall(wire)
            wait_for(lambda: status()["id"] == token, 4, "Wi-Fi command never reached GEM")
    reject(lambda: usb.send(["hello"]), "in-use")
    path = root / "REMOTE/ACK.TXT"

    def committed():
        if path.is_file():
            raw = path.read_bytes()
            ack = codec.parse_ack(raw)
            if ack and (ack["session"], ack["seq"]) == (session, seq):
                if not ack["ok"] or (ack["x"], ack["y"]) != (384, 115):
                    raise ValueError(f"original motion failed {ack}")
                return raw
        return None

    saved = wait_for(committed, 5, "no committed GEM answer")
    pending = status()
    if not pending["pending"] or pending["id"] != token or pending["stored"] != before + 1:
        raise ValueError(f"lost-reply condition was not exercised {pending}")
    print("GEM completed motion, answer uncollected", pending, flush=True)
    with wifi_connection(endpoint) as tls:
        wireless = Desktop(tls, codec)
        first, other = (usb, wireless) if first_usb else (wireless, usb)
        reject(lambda: other.send(["move 385 115"]), "in-use")
        reject(lambda: other.send(["hello", "move 385 115"]), "in-use")
        check_id, fresh = other.send(["hello"])
        if check_id == token or (fresh["x"], fresh["y"]) != (384, 115) or not fresh["version"]:
            raise ValueError(f"missing fresh acknowledgement {fresh}")
        other.send([f"move {x} {y}"])
        reject(lambda: first.exchange(batch("move 386 115")), "id-conflict")
        for port in (first, other):
            if port.exchange(original) != saved:
                raise ValueError("late retry did not receive the original acknowledgement")
        after = status()
        if after["stored"] != before + 3 or after["pending"]:
            raise ValueError(f"unexpected delivery count or pending request {after}")
        current = other.send(["hello"])[1]
        if (current["x"], current["y"]) != (x, y):
            raise ValueError("old motion ran again")
        if usb.send(["crash"])[1].get("crash") != {"present": False}:
            raise ValueError("TOS recorded a fault")
    print("PASS", "USB to Wi-Fi" if first_usb else "Wi-Fi to USB",
          "fresh status, input excluded, late retries preserved, no duplicate move or TOS fault")


def exercise(args):
    sys.path.insert(0, str(args.bench / "scripts"))
    import remote

    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    sd = work / "sd"
    root = sd / "hd"
    shutil.copytree(args.drive, root)
    (sd / "floppies").mkdir()
    flash = work / "flash.bin"
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    home = work / "home"
    home.mkdir()
    with ExitStack() as stack:
        master, slave = os.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", VS_EMUMD_PTY=os.ttyname(slave))
        env.pop("VS_STUDIO_WIFI_PSK", None)
        env.pop("VS_STUDIO_WIFI_PSK_FILE", None)
        card_key = sd / "VSNET.KEY"
        with os.fdopen(os.open(card_key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as stream:
            stack.callback(card_key.unlink)
            original = os.environ.get("VS_STUDIO_WIFI_PSK")
            if original is None:
                stack.callback(os.environ.pop, "VS_STUDIO_WIFI_PSK", None)
            else:
                stack.callback(os.environ.__setitem__, "VS_STUDIO_WIFI_PSK", original)
            os.environ["VS_STUDIO_WIFI_PSK"] = secrets.token_hex(32)
            stream.write(os.environ["VS_STUDIO_WIFI_PSK"])
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            endpoint = sock.getsockname()
        log = stack.enter_context((work / "hatari.log").open("x"))
        cmd = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
               "--tos", args.tos, "--harddrive", "none", "--disk-a", "none",
               "--protect-floppy", "on", "--sound", "off", "--borders", "off",
               "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
               "--confirm-quit", "off", "--md-sd", sd, "--md-firmware",
               args.firmware / "build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
               "--md-option", f"wifi_forward=tcp:{endpoint[1]}:41680", "--cmd-fifo", work / "hatari.fifo"]
        (work / "command.json").write_text(json.dumps(list(map(str, cmd))))
        guest = subprocess.Popen(cmd, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, guest)

        def ready():
            if guest.poll() is not None:
                raise RuntimeError(f"Hatari exited {guest.returncode}")
            if not (root / "VSCTRL/READY.VS1").is_file():
                return False
            try:
                return sample(master, {"diag": 1})["gem"]["polls"]["opens"] >= 3
            except TimeoutError:
                return False

        wait_for(ready, 110, "GEM did not start polling")
        check(master, endpoint, remote, root, args.first_usb)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "bench", "drive", "firmware", "seed", "work"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--first-usb", action="store_true", help="lose the USB reply and query over Wi-Fi")
    exercise(parser.parse_args())
