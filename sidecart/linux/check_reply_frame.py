"""Test competing instruction-change explanations for a saved Studio crash and RC1 reply.

Uses copied binaries and only a private Hatari guest. Neither accessory
address nor the two hypothesized changes were read directly on the ST.
"""
import argparse
import base64
import hashlib
import json
from pathlib import Path
import struct

from PIL import Image

from diagnostics.build_checked_upper import ACCESSORY
from ..gem_control import Desktop
from .check_accessory_pc import send
from .check_studio_fetch import reference
from .check_tos_exits import observe
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for

BASE = 0x17948
MATH = 0xcfa
VERSION = 0x8fa
CASES = {"control": (), "sequence": (MATH,), "version": (VERSION,), "both": (MATH, VERSION)}


def batches(path):
    result = {}
    expired = set()
    for line in path.read_bytes().splitlines():
        row = json.loads(line)
        msg = row.get("message", {})
        if row["event"] == "reply" and msg.get("result") == "expired":
            expired.add(msg.get("gem"))
        if row["event"] == "usb_tx" and "cmd" in msg and "gem" in msg:
            wire = bytes.fromhex(msg["cmd"])
            if result.setdefault(msg["gem"], wire) != wire:
                raise ValueError("duplicate ID with different payload")
    last = list(result.items())[-3:]
    if len(last) != 3 or any(t not in expired for t, _ in last[1:]):
        raise ValueError("expected three launch requests with two expirations")
    return last


def prefixed(data):
    if hashlib.sha256(data).hexdigest() != ACCESSORY:
        raise ValueError("unexpected accessory build")
    # Two 68000 PC-relative hops. The loader sees the same total reservation
    # as the BSS control in check_studio_fetch.
    span = 0x4400
    prefix = (struct.pack(">HH", 0x6000, span-2) + bytes(span-4)) * 2
    text = int.from_bytes(data[2:6], "big")
    if data[-4:] != bytes(4) or len(data) != 28 + text + 6 + 4:
        raise ValueError("expected the position independent build")
    return data[:2] + struct.pack(">I", text + len(prefix)) + data[6:28] + prefix + data[28:]


def value(seq, factor):
    n = 0
    for digit in str(seq):
        n = factor * n + int(digit)
    return n


def case(args):
    physical, entry, studio = reference(args)
    launch, crash, hello = batches(args.trace)
    if hello[1] != (args.card / "CMD.TXT").read_bytes():
        raise ValueError("last transmitted command differs from the card")
    actual = (args.card / "ACK.TXT").read_bytes()
    session, seq = hello[0][:8], int(hello[0][8:], 16)
    if actual.split()[:3] != [b"RC1", session.encode(), str(value(seq, 6)).encode()]:
        raise ValueError("expected the saved malformed header")
    source = (args.drive / "GEMCTL.ACC").read_bytes()
    code = source[28:28+int.from_bytes(source[2:6], "big")]
    if code[MATH:MATH+4].hex() != "d0aeffb8" or code[VERSION:VERSION+4].hex() != "246effec":
        raise ValueError("accessory differs at the candidate instructions")
    work = args.work
    fifo = work / "hatari.fifo"
    paths = work / "sd/hd/REMOTE"
    changes = CASES[args.case]

    def prepare(root):
        (root / "GEMCTL.ACC").write_bytes(prefixed(source))

    with boot(args, prepare) as (usb, net, codec):
        for (token, data), cmd in zip((launch, crash, hello), ("dclick 173 54", "crash", "hello"), strict=True):
            if codec.make_batch(token[:8], int(token[8:], 16), [cmd]) != data:
                raise ValueError(f"invalid captured {cmd} request")
        desk = Desktop(usb, codec)
        if desk.send(["crash"])[1]["crash"]["present"]:
            raise ValueError("unexpected prior fault")
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as folder:
            label = root.crop((135, 119, 383, 128))
            icon = folder.crop((355, 71, 422, 80))
        desk.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, label)
        desk.send([f"dclick {x+306} {y-17}"])
        wait_for_picture(fifo, work, icon)
        # Keep the files unchanged. Verify every byte at the Studio entry
        # before and after toggling a bit at the designated guest sites.
        addresses = [entry+0x2dcc] + [BASE+off for off in changes]
        lines = ["savebin before.bin #0 #262144"]
        for addr in addresses:
            original = studio[addr-entry] if addr >= entry else code[addr-BASE]
            lines.append(f"memwrite b #{addr} #{original ^ 0x40}")
        lines.append("savebin after.bin #0 #262144")
        (work / "entry.ini").write_text("\n".join(lines) + "\n")
        hatari_command(fifo, f"hatari-debug b pc = #{entry} :once :trace :file entry.ini")
        send(desk, codec, launch[0], "dclick 173 54")
        path = work / "after.bin"
        wait_for(lambda: path.exists() and path.stat().st_size == 262144, 15, "no entry capture")
        original = bytearray((work / "before.bin").read_bytes())
        for start, data in ((entry, studio), (BASE, code)):
            if original[start:start+len(data)] != data:
                raise ValueError(f"initial program mismatch at {start:#x}")
        for addr in addresses:
            original[addr] ^= 0x40
        if original != path.read_bytes():
            raise ValueError("unexpected substitution in guest RAM")
        print("changed guest high bytes", [hex(x) for x in addresses], flush=True)
        fault = observe(fifo, work, 3)
        if any(i not in range(16, 20) and a != b for i, (a,b) in enumerate(zip(fault, physical, strict=True))):
            raise ValueError("different exception outside D3")
        opens = sample(usb, {"diag": 1})["gem"]["polls"]["opens"]
        wait_for(lambda: sample(usb, {"diag": 1})["gem"]["polls"]["opens"] > opens, 8, "no GEM poll")
        previous = None
        for token, data in (crash, hello):
            request = data.split(b"\r\n")[1].decode()
            expected = value(int(token[8:], 16), 6 if MATH in changes else 10)
            try:
                wire = desk.exchange({"gem": token, "cmd": data.hex()})
            except RuntimeError as exc:
                if MATH not in changes or str(exc) != "GEM bridge returned expired":
                    raise
                wire = None
            if (wire is None) != (MATH in changes):
                raise ValueError("unexpected bridge response")
            if (paths / "CMD.TXT").read_bytes() != data:
                raise ValueError("SD command bytes differ")
            ack = (paths / "ACK.TXT").read_bytes()
            if wire is not None and ack != wire:
                raise ValueError("wire reply differs from SD card")
            (work / (request+".ack")).write_bytes(ack)
            header, body, end = ack.split(b"\r\n")
            if end or header != f"RC1 {token[:8]} {expected} ok 173 54 1".encode():
                raise ValueError(f"unexpected header {header!r}")
            print(request, header.decode(), "expired" if wire is None else "delivered", flush=True)
            if request == "crash":
                if body.rstrip() != b"X TOS1 " + base64.b64encode(fault):
                    raise ValueError("mismatched TOS record in reply")
                previous = ack
            elif VERSION in changes:
                prefix = b"V REMOTE 1 rom="
                pos = len(header) + 2 + len(prefix)
                if body.rstrip() != prefix + previous[pos:pos+2] + b" buttons=0 shot=live":
                    raise ValueError(f"unexpected skipped version fields {body!r}")
            elif body.rstrip() != b"V REMOTE 1 rom=d331af30 inject=rom menu=0 shift=00 buttons=0 shot=live":
                raise ValueError("missing version details")
        if (ack == actual) != (args.case == "both"):
            raise ValueError(f"unexpected match result {ack!r}")
        print("saved reply identical", ack == actual, "bytes", len(ack))
        video_frame(fifo, work).save(work / "returned.png")
    print("PASS", args.case, "private guest instruction comparison")


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "drive", "bench", "disk", "hatari", "tos", "firmware", "seed",
                 "log", "trace", "card", "reference", "studio-reference"):
        p.add_argument("--"+name, required=True, type=lambda x: Path(x).resolve())
    p.add_argument("--case", required=True, choices=CASES)
    case(p.parse_args())
