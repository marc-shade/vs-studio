#!/usr/bin/env python3
"""Operate the GEM desktop through SidecarTridge."""
import argparse
import json
import os
from pathlib import Path
import re
import secrets
import struct
import sys

if __package__:
    from .control import transact
    from .ports import command_port, port_arguments, replies
else:
    from control import transact
    from ports import command_port, port_arguments, replies


def read_signal(fd):
    """Single USB request. The Pico can answer without the ST accessory."""
    token = secrets.token_hex(8)
    wire = f'{{"signal":"{token}"}}\n'.encode("ascii")
    for reply in replies(fd, wire, 3, 4, 640):
        if reply.get("signal") != token:
            continue
        state = reply.get("result")
        if state == "usb-only":
            raise ValueError("signal requires the Pico USB relay")
        if reply.get("source") not in ("pico", "emumd"):
            raise ValueError("unknown radio diagnostic source")
        for field in ("ms", "sample_ms", "retry_ms"):
            if type(reply.get(field)) is not int or not 0 <= reply[field] <= 0xffffffff:
                raise ValueError(f"invalid radio {field}")
        if "rssi_dbm" not in reply or "quality" not in reply:
            raise ValueError("incomplete radio diagnostic reply")
        dbm, label = reply["rssi_dbm"], reply["quality"]
        if state == "ok":
            if type(dbm) is not int or not -127 <= dbm < 0 or not isinstance(label, str) or not label:
                raise ValueError("invalid signal measurement")
        elif (state not in ("busy", "cooldown", "offline", "unavailable")
              or dbm is not None or label is not None):
            raise ValueError("invalid radio diagnostic reply")
        return reply
    raise TimeoutError("no radio response on USB (requires Drives + GEM Signal firmware and relay)")


def frame_state(ack, *, region=False):
    """Decode the fixed, read-only AES observation from the bench accessory."""
    data = ack.get("version")
    if (not isinstance(data, dict) or data.get("version") != "1" or
            data.get("rom") != "d331af30" or ack.get("rez") != 1):
        raise ValueError("window diagnostics require GEMVIEW, bench TOS 1.00 and ST Medium")
    fields = [("freeze", 4), ("top", 4), ("desk", 16)]
    if region:
        fields.extend([("flags", 4), ("slot", 1), ("more", 1), ("area", 16)])
    for field, size in fields:
        value = data.get(field)
        if not isinstance(value, str) or len(value) != size or not re.fullmatch("[0-9a-f]+", value):
            raise ValueError(f"missing or invalid GEM window field {field}")
    state = {"freeze": int(data["freeze"], 16),
             "top": struct.unpack(">h", bytes.fromhex(data["top"]))[0],
             "desk": list(struct.unpack(">4h", bytes.fromhex(data["desk"])))}
    if region:
        if data["slot"] not in ("0", "1", "2", "3") or data["more"] not in ("0", "1"):
            raise ValueError("invalid GEM rectangle list")
        known = data["slot"] in ("1", "2")
        if not known and (data["more"] != "0" or int(data["area"], 16)):
            raise ValueError("unexpected GEM rectangle for unread list")
        state.update(flags=int(data["flags"], 16),
                     region={"0": "empty", "1": "first", "2": "second", "3": "unknown"}[data["slot"]],
                     more=bool(int(data["more"])) if known else None,
                     area=list(struct.unpack(">4h", bytes.fromhex(data["area"]))) if known else None)
    return state


class Desktop:
    def __init__(self, fd, codec):
        self.fd = fd
        self.codec = codec

    def exchange(self, request, part=0):
        token = request["gem"]
        wire = json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n"
        if len(wire) > 512:
            raise ValueError("batch exceeds the cartridge's record size")
        for reply in replies(self.fd, wire, 22, .25, 640):
            if reply.get("gem") != token or reply.get("part") != part:
                continue
            if reply.get("result") != "ok":
                raise RuntimeError(f"GEM bridge returned {reply.get('result')}")
            return bytes.fromhex(reply["hex"])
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

    def frame(self, *, region=False, repaint=False):
        _, ack = self.send(["region" if region or repaint else "frame"])
        state = frame_state(ack, region=region or repaint)
        if repaint:
            before = {key: state[key] for key in ("freeze", "top", "desk")}
            if (before != {"freeze": 1, "top": 1, "desk": [0, 11, 640, 189]} or
                    state["flags"] != 1 or state["more"] is not False or
                    state["area"] != [64, 16, 562, 154]):
                raise ValueError(f"repaint refused for GEM window state {state}")
            if not (0 <= ack["x"] < 640 and 11 <= ack["y"] < 200):
                raise ValueError("move the pointer below the menu before repaint")
            _, ack = self.send(["repaint"])
            after = frame_state(ack)
            if after != {**before, "freeze": 0}:
                raise ValueError(f"unexpected state after repaint {after}")
            ack["before"], ack["region_before"], state = before, state, after
        ack["frame"] = state
        return ack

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
    port_arguments(parser)
    parser.add_argument("--bench", type=Path, default=os.environ.get("ATARI_BENCH"),
                        help="atari-1040st checkout containing the accessory and RC1 codec")
    parser.add_argument("action", choices=["status","signal","crash","frame","region","repaint","screen","type","launch-studio","tap","key","batch","move","click","dclick","drag","down","up"])
    parser.add_argument("args", nargs=argparse.REMAINDER)
    opt = parser.parse_args()
    if opt.action in ("frame", "region", "repaint") and opt.args:
        parser.error(f"{opt.action} takes no arguments")
    if opt.action == "signal":
        if opt.wifi or opt.links or opt.args:
            parser.error("signal takes no arguments and requires a USB link or tty")
        with command_port(opt) as fd:
            reading = read_signal(fd)
        print(json.dumps(reading))
        return 0 if reading["result"] == "ok" else 2
    if opt.bench:
        sys.path.insert(0, str(opt.bench.resolve() / "scripts"))
    try:
        import remote
        import stprobe
    except ImportError as exc:
        parser.error(f"set --bench to the atari-1040st checkout ({exc})")
    with command_port(opt) as fd:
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
        elif opt.action in ("frame", "region", "repaint"):
            ack = desktop.frame(region=opt.action == "region", repaint=opt.action == "repaint")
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
        sys.exit(main())
    except (OSError, ValueError, RuntimeError) as exc:
        sys.exit(str(exc))
