#!/usr/bin/env python3
"""Operate the GEM desktop over the local SidecarTridge serial port."""
import argparse
import json
import os
from pathlib import Path
import secrets
import select
import sys
import time

if __package__:
    from .control import transact
    from .ports import client, connection
else:
    from control import transact
    from ports import client, connection


class Desktop:
    def __init__(self, fd, codec):
        self.writer, self.reader = fd if isinstance(fd, tuple) else (fd, fd)
        self.codec = codec

    def exchange(self, request, part=0):
        token = request["gem"]
        wire = json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n"
        if len(wire) > 512:
            raise ValueError("batch exceeds the cartridge's USB record size")
        deadline = time.monotonic() + 22
        retry = 0
        buffer = bytearray()
        while (now := time.monotonic()) < deadline:
            if now >= retry:
                if os.write(self.writer, wire) != len(wire):
                    raise OSError("short serial write")
                retry = now + .25
            if not select.select([self.reader], [], [], max(0, min(retry, deadline)-now))[0]:
                continue
            data = os.read(self.reader, 1024)
            if not data:
                raise ConnectionError("SidecarTridge disconnected")
            buffer.extend(data)
            while b"\n" in buffer:
                line, _, buffer = buffer.partition(b"\n")
                try:
                    reply = json.loads(line)
                except (ValueError, UnicodeDecodeError):
                    continue
                if not isinstance(reply, dict) or reply.get("gem") != token or reply.get("part") != part:
                    continue
                if reply.get("result") != "ok":
                    raise RuntimeError(f"GEM bridge returned {reply.get('result')}")
                return bytes.fromhex(reply["hex"])
            if len(buffer) > 640:
                raise ValueError("oversized GEM response")
        raise TimeoutError("no matching GEM reply; check the firmware, boot accessory and GEM desktop")

    def send(self, commands):
        session = secrets.token_hex(4)
        seq = secrets.randbelow(999999999) + 1
        token = session + f"{seq:08x}"
        batch = self.codec.make_batch(session, seq, commands)
        if len(batch) > 224:
            raise ValueError("GEM batch exceeds 224 bytes")
        ack = self.codec.parse_ack(self.exchange({"gem": token, "cmd": batch.hex()}))
        if not ack or (ack["session"], ack["seq"]) != (session, seq):
            raise ValueError("invalid Atari acknowledgement")
        if not ack["ok"]:
            raise RuntimeError(f"Atari rejected command {ack['error']}")
        return token, ack

    def fetch(self, token, kind, size):
        data = bytearray()
        for part in range((size+127)//128):
            block = self.exchange({"gem": token, "get": kind, "part": part}, part)
            if len(block) != min(128, size-len(data)):
                raise ValueError(f"short {kind} block {part}")
            data.extend(block)
        return bytes(data)

    def type_text(self, text):
        token, ack = self.send(["hello"])
        layout = self.codec.keymap(self.fetch(token, "keys", 384))
        commands = []
        for c in text:
            if c not in layout:
                raise ValueError(f"Atari keyboard layout has no key for {c!r}")
            sc, mods = layout[c]
            commands.append(f"tap {sc:02X}" + (" " + mods if mods else ""))
        for i in range(0, len(commands), 16):
            _, ack = self.send(commands[i:i+16])
        return ack


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    port = parser.add_mutually_exclusive_group(required=True)
    port.add_argument("--tty", type=Path)
    port.add_argument("--link", type=Path, help="owner-only directory created by relay.py")
    parser.add_argument("--bench", type=Path, default=os.environ.get("ATARI_BENCH"),
                        help="atari-1040st checkout containing the accessory and RC1 codec")
    parser.add_argument("action", choices=["status","crash","screen","type","launch-studio","tap","key","batch","move","click","dclick","drag","down","up"])
    parser.add_argument("args", nargs=argparse.REMAINDER)
    opt = parser.parse_args()
    if opt.bench:
        sys.path.insert(0, str(opt.bench.resolve() / "scripts"))
    try:
        import remote
        import stprobe
    except ImportError as exc:
        parser.error(f"set --bench to the atari-1040st checkout ({exc})")
    with (client(opt.link) if opt.link else connection(opt.tty)) as fd:
        desktop = Desktop(fd, remote)
        if opt.action == "screen" and len(opt.args) == 1:
            token, ack = desktop.send(["shot"])
            png = stprobe.degas_to_png(desktop.fetch(token, "screen", 32034), native=True)
            Path(opt.args[0]).write_bytes(png)
            ack["screen"] = opt.args[0]
        elif opt.action == "type" and len(opt.args) == 1:
            ack = desktop.type_text(opt.args[0])
        elif opt.action == "status" and not opt.args:
            _, ack = desktop.send(["hello"])
        elif opt.action == "crash" and not opt.args:
            _, ack = desktop.send(["crash"])
            if "crash" not in ack:
                raise ValueError("missing crash record reply; check GEMCTL.ACC and the bench codec")
        elif opt.action == "launch-studio":
            command = remote.mouse_command("dclick", opt.args)
            # Studio deliberately ignores a request present at its own startup. Only
            # repeat a read-only query with a fresh ID, never the double-click.
            _, ack = desktop.send([command])
            for attempt in range(3):
                try:
                    ack["studio"] = transact(fd, "S", (), 6)
                    break
                except TimeoutError:
                    if attempt == 2:
                        raise TimeoutError("GEM acknowledged the double-click, but Studio did not answer. Capture the desktop before trying another click.")
        elif opt.action in remote.MOUSE_VERBS:
            _, ack = desktop.send([remote.mouse_command(opt.action, opt.args)])
        elif opt.action in ("tap","key"):
            _, ack = desktop.send([remote.keyboard_command(opt.action, opt.args)])
        elif opt.action == "batch" and opt.args:
            _, ack = desktop.send(opt.args)
        else:
            parser.error("status takes no arguments; screen takes a PNG path; type takes one text argument")
    print(json.dumps(ack))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RuntimeError) as exc:
        sys.exit(str(exc))
