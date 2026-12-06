#!/usr/bin/env python3
"""Read VS Studio state or select its Tracks or Arrange page over a SidecarTridge USB tty."""
import argparse
import fcntl
import json
import os
import secrets
import select
import sys
import termios
import time
import tty
from pathlib import Path

OPS = {"state": "S", "tracks": "T", "arrange": "A"}
PAGES = ("Tracks", "Arrange", "Editor", "Session", "Takes", "Audio", "Joystick")


def exchange(device, action, timeout):
    token = secrets.token_hex(8)
    request = json.dumps({"v": 1, "id": token, "op": OPS[action]},
                         separators=(",", ":")).encode("ascii") + b"\n"
    fd = os.open(device, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.isatty(fd):
            raise ValueError("expected a USB serial tty")
        saved = termios.tcgetattr(fd)
        try:
            tty.setraw(fd)
            deadline = time.monotonic() + timeout
            retry_at = 0
            buf = bytearray()
            while (now := time.monotonic()) < deadline:
                if now >= retry_at:
                    if os.write(fd, request) != len(request):
                        raise OSError("short serial write")
                    retry_at = now + .35
                if not select.select([fd], [], [], max(0, min(retry_at, deadline) - now))[0]:
                    continue
                block = os.read(fd, 256)
                if not block:
                    raise ConnectionError("cartridge disconnected")
                buf.extend(block)
                while b"\n" in buf:
                    line, _, rest = buf.partition(b"\n")
                    buf = bytearray(rest)
                    try:
                        msg = json.loads(line)
                    except (UnicodeDecodeError, json.JSONDecodeError):
                        continue
                    if not isinstance(msg, dict) or msg.get("v") != 1 or msg.get("id") != token:
                        continue
                    result = msg.get("result")
                    if result == "expired":
                        raise TimeoutError("SidecarTridge received the request. Timed out waiting for VS Studio.")
                    if result not in ("ok", "busy"):
                        raise RuntimeError(f"cartridge reported {result!r}")
                    for field, lo, hi in (("page",0,6), ("desk",0,5), ("strip",1,16),
                                          ("bank",1,2), ("track",1,16)):
                        if type(msg.get(field)) is not int or not lo <= msg[field] <= hi:
                            raise ValueError(f"invalid guest {field}")
                    msg["page"] = PAGES[msg["page"]]
                    return msg
                if len(buf) > 512:
                    raise ValueError("serial reply exceeds limit")
            raise TimeoutError("no matching Studio acknowledgement")
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, saved)
    finally:
        os.close(fd)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tty", required=True, type=Path)
    # Allow one more retry after the cartridge's five-second guest deadline.
    parser.add_argument("--timeout", type=float, default=6)
    parser.add_argument("action", choices=OPS)
    args = parser.parse_args()
    if not 0 < args.timeout <= 60:
        parser.error("--timeout must be greater than zero and at most 60 seconds")
    try:
        state = exchange(args.tty, args.action, args.timeout)
    except (OSError, ValueError, RuntimeError, termios.error) as exc:
        print(str(exc), file=sys.stderr)
        return 1
    print(json.dumps(state))
    return 0 if state["result"] == "ok" else 2


if __name__ == "__main__":
    sys.exit(main())
