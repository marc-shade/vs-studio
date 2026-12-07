#!/usr/bin/env python3
"""Share a VS Studio cartridge with local clients through two owner-only FIFOs."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import select
import signal
import termios
import sys

# Import the shared client in script and module entry points.
if __package__:
    from .ports import connection
else:
    from ports import connection

LIMITS = {"S": (), "A": (), "T": (), "I": (), "G": (), "B": (249,), "J": (31,),
          "F": (15,), "K": (255,), "D": (639, 199, 639, 199),
          **{op: (639, 199) for op in ("C", "H", "M", "U")}}


def allowed(line):
    try:
        msg = json.loads(line)
    except (ValueError, UnicodeError, RecursionError):
        return False
    if isinstance(msg, dict) and "gem" in msg:
        token = msg["gem"]
        if not isinstance(token, str) or not re.fullmatch("[0-9a-f]{16}", token):
            return False
        if "cmd" in msg:
            data = msg["cmd"]
            if not isinstance(data, str) or not re.fullmatch(r"(?:[0-9a-f]{2}){1,224}", data):
                return False
            canonical = {"gem": token, "cmd": data}
        else:
            kind, part = msg.get("get"), msg.get("part")
            if kind not in ("screen","keys") or type(part) is not int or not 0 <= part <= (250 if kind=="screen" else 2):
                return False
            canonical = {"gem": token, "get": kind, "part": part}
        return line == json.dumps(canonical, separators=(",", ":")).encode("ascii")
    if not isinstance(msg, dict) or type(msg.get("v")) is not int or msg["v"] != 1:
        return False
    op, token = msg.get("op"), msg.get("id")
    if not isinstance(op, str) or op not in LIMITS or not isinstance(token, str) or not re.fullmatch("[0-9a-f]{16}", token):
        return False
    bounds = LIMITS[op]
    args = msg.get("args", [])
    if not isinstance(args, list) or len(args) != len(bounds):
        return False
    if any(type(v) is not int or not 0 <= v <= bound for v, bound in zip(args, bounds)):
        return False
    if op == "J" and not args[0]:
        return False
    canonical = {"v": 1, "id": token, "op": op}
    if bounds:
        canonical["args"] = args
    return line == json.dumps(canonical, separators=(",", ":")).encode("ascii")


def serve(serial, directory):
    directory.mkdir(mode=0o700)
    with ExitStack() as stack:
        stack.callback(directory.rmdir)
        channels = []
        for name in ("input", "output"):
            path = directory / name
            os.mkfifo(path, 0o600)
            stack.callback(path.unlink)
            fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
            stack.callback(os.close, fd)
            channels.append(fd)
        rx, tx = channels
        print("Studio endpoint", directory, flush=True)
        pending = bytearray()
        discard = False
        while True:
            readable, _, _ = select.select([serial, rx], [], [])
            if serial in readable:
                data = os.read(serial, 512)
                if not data:
                    raise ConnectionError("cartridge disconnected")
                # The client resends a request if its reader closes or stalls.
                try:
                    os.write(tx, data)
                except BlockingIOError:
                    continue
            if rx in readable:
                for value in os.read(rx, 512):
                    if value == 10:
                        if not discard and allowed(pending):
                            line = pending + b"\n"
                            if os.write(serial, line) != len(line):
                                raise OSError("short serial write")
                        pending.clear()
                        discard = False
                    elif len(pending) < 511:
                        pending.append(value)
                    else:
                        discard = True


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--tty", required=True, type=Path)
    ap.add_argument("--directory", required=True, type=Path, help="new folder under a user-owned parent")
    args=ap.parse_args()
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        with connection(args.tty) as fd:
            if os.geteuid() == 0:
                # Only opening the selected tty can require elevated access.
                uid, gid = int(os.environ["SUDO_UID"]), int(os.environ["SUDO_GID"])
                if not uid:
                    raise PermissionError("run as the Studio operator")
                os.setgroups([])
                os.setgid(gid)
                os.setuid(uid)
            serve(fd, args.directory)
    except (ValueError, KeyError, OSError, termios.error) as exc:
        print(exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
