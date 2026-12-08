#!/usr/bin/env python3
"""Operate the running VS Studio application through SidecarTridge."""
import argparse
import json
import os
from pathlib import Path
import secrets
import sys
import tempfile
import termios
import time

if __package__:
    from .ports import client, command_port, connection, port_arguments, replies, studio_opens
else:
    from ports import client, command_port, connection, port_arguments, replies, studio_opens

PAGES = ("Tracks", "Arrange", "Editor", "Session", "Takes", "Audio", "Joystick")
DESKS = ("tracks-1-8", "tracks-9-16", "inputs", "eq-aux", "effects", "routing")
STICK = ("up", "down", "left", "right", "fire")
KEYS = {"enter": 13, "escape": 27, "backspace": 8, "space": 32, "delete": 127}
# Keep the original three commands usable with the first USB cartridge firmware.
OPS = {"state": "S", "tracks": "T", "arrange": "A", "info": "I",
       "click": "C", "drag": "D", "hold": "H", "move": "M", "release": "U",
       "key": "K", "joy": "J", "screen": "G"}
PROMPTS = ("none", "record", "exit", "load-session", "restore-mix", "store-locator",
           "apply-audio-edit", "restore-routing", "change-effect")
TRANSPORT = ("zero", "rewind", "forward", "play", "stop", "record", "punch-out")


def key_code(key):
    if len(key) == 1 and 0 <= ord(key) <= 255:
        return ord(key)
    name=key.lower()
    for index in range(1,7):
        if name==f"shift-f{index}":
            return index
    if name=="f1":
        return 16
    for index in range(2,11):
        if name==f"f{index}":
            return 15+index
    if key.lower() in KEYS:
        return KEYS[key.lower()]
    raise ValueError("use one Atari character or " + ", ".join(KEYS))


def transact(fd, op, args, timeout, token=None):
    token = token or secrets.token_hex(8)
    msg = {"v": 1, "id": token, "op": op}
    if args:
        msg["args"] = args
    request = json.dumps(msg, separators=(",", ":")).encode("ascii") + b"\n"
    if timeout is None:
        timeout = 6 if op in ("S", "T", "A", "I", "B") else 31
    if len(request) > 80:
        raise ValueError("Studio request exceeds the cartridge record size")
    for msg in replies(fd, request, timeout, .35, 512):
        if msg.get("v") != 1 or msg.get("id") != token:
            continue
        result = msg.get("result")
        if result == "expired":
            raise TimeoutError("SidecarTridge received the request. Timed out waiting for VS Studio.")
        if result not in ("ok", "busy"):
            raise RuntimeError(f"cartridge reported {result!r}")
        if op == "B":
            if msg.get("block") != args[0]:
                continue
            raw = bytes.fromhex(msg["hex"])
            if len(raw) != 128:
                raise ValueError("invalid screen block")
            return raw
        for field, lo, hi in (("page", 0, 6), ("desk", 0, 5), ("strip", 1, 16),
                              ("bank", 1, 2), ("track", 1, 16)):
            if type(msg.get(field)) is not int or not lo <= msg[field] <= hi:
                raise ValueError(f"invalid guest {field}")
        msg["page"] = PAGES[msg["page"]]
        if op not in ("S", "T", "A"):
            pending = msg.get("pending")
            if type(pending) is not int or not 0 <= pending < len(PROMPTS):
                raise ValueError("invalid guest prompt")
            msg["prompt"] = PROMPTS[pending]
        return msg
    raise TimeoutError("no matching Studio acknowledgement")


def studio_poll_count(fd, timeout):
    # The operator relay exposes just this counter to its FIFO clients.
    relay = isinstance(fd, tuple)
    token = secrets.token_hex(8) if relay else None
    request = (f'{{"studio_polls":"{token}"}}\n' if relay else '{"diag":1}\n').encode("ascii")
    for reply in replies(fd, request, timeout, .35 if relay else timeout, 640):
        if relay:
            if reply.get("studio_polls") != token:
                continue
            opens = reply.get("opens")
        else:
            if reply.get("diag") != 1:
                continue
            opens = studio_opens(reply)
        if type(opens) is not int or not 0 <= opens <= 0xffffffff:
            raise ValueError("cartridge did not report a Studio mailbox poll count")
        return opens
    raise TimeoutError("no Studio poll count from the cartridge or relay")


def wait_ready(fd, timeout=None):
    deadline = time.monotonic() + (15 if timeout is None else timeout)

    def remaining():
        seconds = deadline - time.monotonic()
        if seconds <= 0:
            raise TimeoutError("Studio did not start polling its command file")
        return seconds

    baseline = studio_poll_count(fd, remaining())
    # Studio reads and skips a pending command once during startup. A second
    # open confirms its event loop has begun polling before we issue state.
    while True:
        time.sleep(min(.15, remaining()))
        current = studio_poll_count(fd, remaining())
        if current < baseline:
            baseline = current
        if current - baseline >= 2:
            return transact(fd, "S", (), min(remaining(), 6))


def save_screen(raw, path):
    from PIL import Image
    pixels = bytearray()
    for i in range(0, len(raw), 4):
        p0 = int.from_bytes(raw[i:i+2], "big")
        p1 = int.from_bytes(raw[i+2:i+4], "big")
        pixels.extend(((p0 >> bit) & 1) | (((p1 >> bit) & 1) << 1) for bit in range(15, -1, -1))
    image = Image.frombytes("P", (640, 200), bytes(pixels))
    # ST registers 0x776, 0x730, 0x054, 0x001. Keep native targeting coordinates.
    image.putpalette([238, 238, 204, 238, 102, 0, 0, 170, 136, 0, 0, 34])
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as f:
        tmp = Path(f.name)
    try:
        image.save(tmp, "PNG")
        os.replace(tmp, path)
    finally:
        tmp.unlink(missing_ok=True)


def exchange(device, action, timeout=None, args=(), *, link=False):
    with (client(device) if link else connection(device)) as fd:
        return transact(fd, OPS[action], args, timeout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    port_arguments(parser)
    parser.add_argument("--timeout", type=float, help="deadline in seconds (total for wait-ready, per request otherwise)")
    actions = parser.add_subparsers(dest="action", required=True)
    for cmd in ("state", "tracks", "arrange", "info"):
        actions.add_parser(cmd)
    actions.add_parser("wait-ready", help="wait for Studio to poll its mailbox, then read its state")
    for cmd in ("click", "hold", "move", "release", "drag"):
        sub = actions.add_parser(cmd)
        for axis in (("x", "y", "end_x", "end_y") if cmd == "drag" else ("x", "y")):
            sub.add_argument(axis, type=int)
    actions.add_parser("joy").add_argument("inputs", nargs="+", choices=STICK)
    actions.add_parser("key").add_argument("character")
    actions.add_parser("screen").add_argument("output", type=Path)
    actions.add_parser("page").add_argument("page", choices=[p.lower() for p in PAGES])
    actions.add_parser("desk").add_argument("desk", choices=DESKS)
    actions.add_parser("transport").add_argument("command", choices=TRANSPORT)
    confirm = actions.add_parser("confirm", help="answer only the specified open confirmation")
    confirm.add_argument("answer", choices=("yes", "no"))
    confirm.add_argument("prompt", choices=PROMPTS[1:])
    opt = parser.parse_args()
    if opt.timeout is not None and not 0 < opt.timeout <= 60:
        parser.error("--timeout must be greater than zero and at most 60 seconds")
    try:
        with command_port(opt) as fd:
            def send(op, *values):
                return transact(fd, op, values, opt.timeout)
            action = opt.action
            if action == "wait-ready":
                result = wait_ready(fd, opt.timeout)
            elif action in ("click", "hold", "move", "release", "drag"):
                xy = [opt.x, opt.y]
                if action == "drag":
                    xy.extend((opt.end_x, opt.end_y))
                if any(not 0 <= v < (640, 200)[i % 2] for i, v in enumerate(xy)):
                    raise ValueError("coordinates must be within 640 x 200")
                result = send(OPS[action], *xy)
            elif action == "joy":
                result = send("J", sum(1 << STICK.index(name) for name in set(opt.inputs)))
            elif action == "key":
                result = send("K", key_code(opt.character))
            elif action == "page":
                index = [p.lower() for p in PAGES].index(opt.page)
                if index == 6:
                    result = send("C", 375, 5)
                    if result["result"] == "ok" and result["page"] == "Session":
                        result = send("C", 410, 82)
                else:
                    result = send("C", (112, 200, 288, 375, 460, 550)[index], 5)
            elif action == "desk":
                result = send("C", 50 + 106 * DESKS.index(opt.desk), 181)
            elif action == "transport":
                result = send("C", 28 + 56 * TRANSPORT.index(opt.command), 17)
            elif action == "confirm":
                result = send("F", 2 * (PROMPTS.index(opt.prompt) - 1) + (opt.answer == "yes"))
            elif action == "screen":
                result = send("G")
                if result["result"] == "ok":
                    raw = b"".join(transact(fd, "B", [i], opt.timeout, result["id"]) for i in range(250))
                    save_screen(raw, opt.output)
                    result["screen"] = str(opt.output)
            else:
                result = send(OPS[action])
    except (OSError, ValueError, RuntimeError, termios.error) as exc:
        print(str(exc), file=sys.stderr)
        return 1
    print(json.dumps(result))
    return 0 if result["result"] == "ok" else 2


if __name__ == "__main__":
    sys.exit(main())
