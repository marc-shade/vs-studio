"""Compare GEMDOS routing after one transient supervisor-bit read in Hatari.

Target an idle accessory Fopen in the measured 1 MiB TOS 1.00 guest. Change
only the memory byte read by BTST. Restore it before the branch executes.
Require an actual false exit in the control and exactly one corrected open
in the candidate. All input and diagnostic traffic uses private endpoints.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from .check_idle_guard import site
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def run(args):
    work = args.work
    raw = args.guest.read_bytes()
    profile = args.firmware / "build"
    meta = json.loads((profile/"guest.json").read_text())
    guard = bool(meta.get("trap_check"))
    if (guard == args.control or sha256(raw).hexdigest() != meta["guest_sha256"]
            or sha256((profile/"drives-emulator.mdfw").read_bytes()).hexdigest()
            != meta["plugin_sha256"]):
        raise ValueError("guest or plugin does not match the selected comparison")
    btst = site(raw, "0817 0005 6622 4e68 3010" if guard else "0817 0005 6606 4e68 3010")
    branch = btst + 6 + raw[btst-0xfa0000+5]
    table = site(raw, "203b 0006 6000 0162", 8) - 0xfa0000
    pterm = int.from_bytes(raw[table:table+4], "big")

    def read(label):
        path = work / (label+".bin")
        wait_for(lambda: path.exists() and path.stat().st_size == 1 << 20,
                 6, f"no {label} snapshot")
        return path.read_bytes()

    with boot(args, lambda root: root.is_dir()) as (fd, net, codec):
        wire, radio = Desktop(fd, codec), Desktop(net, codec)
        if not wire.send(["hello"])[1]["version"]:
            raise ValueError("missing initial GEM response")
        time.sleep(1)
        cursor = sample(fd, {"diag": 1})["drive_seq"]
        # Do not set PC, SR, the handler address, any Dn or the opcode.
        # Check that the real branch takes the supervisor path and that
        # dispatch subsequently reaches the linked Pterm entry.
        arm = ""
        for name, pc, condition, extra in reversed([
            ("before", btst, " && a7 = $85dc", "memwrite b $85dc $23\nsavebin edit.bin #0 #1048576\n"),
            ("read", btst+4, "", "memwrite b $85dc $03\nsavebin restored.bin #0 #1048576\n"),
            ("super", branch, "", ""),
            ("pterm", pterm, "", ""),
        ]):
            (work/(name+".ini")).write_text(f"cpureg\nsavebin {name}.bin #0 #1048576\n{extra}{arm}")
            arm = f"b pc = #{pc}{condition} :trace :once :file {name}.ini\n"
        hatari_command(work/"hatari.fifo", "hatari-debug "+arm.strip())
        before, edited, seen, restored, supervisor, entry = [
            read(s) for s in ("before", "edit", "read", "restored", "super", "pterm")]
        sr, pc = before[0x85dc:0x85de], int.from_bytes(before[0x85de:0x85e2], "big")
        if (sr != b"\x03\x00" or before[0x85e2:0x85e4] != bytes(2)
                or before[pc-2:pc+4] != bytes.fromhex("4e41 508f 4e75")
                or any(before[0x380:0x384])):
            raise ValueError("wrong call site or existing TOS exception")
        expected = before[:0x85dc] + b"\x23" + before[0x85dd:]
        if edited != expected or seen != edited or restored != before or supervisor != restored:
            raise ValueError("status change did not span exactly one read")
        owner = int.from_bytes(entry[0x602c:0x6030], "big")
        if not owner or entry[0x85dc:0x85e4] != before[0x85dc:0x85e4]:
            raise ValueError("lost process owner or unexpected exception frame")
        time.sleep(1.3)
        stop = sample(fd, {"diag": 1})["drive_seq"]
        calls, pages, frames, owners = [], [], [], []
        while cursor < stop:
            page = sample(fd, {"diag": 2, "after": cursor})
            if (page["lost"] or page.get("tos") or not page["calls"]
                    or page["through"] != cursor + len(page["calls"])):
                raise ValueError(f"saved fault or missing history at {cursor}")
            frames.extend([[len(calls)+i, *f] for i, *f in page.get("frames", [])])
            owners.extend([[len(calls)+i, base] for i, base in page["pterm_owners"]])
            calls.extend(c for _, c in page["calls"])
            pages.append(page)
            cursor = page["through"]
        (work/"history.json").write_text(json.dumps(pages, indent=2)+"\n")
        if calls.count(0x43d) < 4 or calls[-2:] != [0x43d, 0x43d]:
            raise ValueError("GEM did not resume regular polling")
        if guard:
            if owners or set(calls) != {0x482, 0x43d} or calls.count(0x482) != 1 or len(frames) != 1:
                raise ValueError(f"expected one diagnostic and no exit {calls}, {owners}, {frames}")
            offset, kind, caller, status, op, addr = frames[0]
            if (calls[offset:offset+2] != [0x482, 0x43d] or kind != 2 or caller != pc
                    or status != 0x0300 or op != 0x3d or before[addr:addr+2] != b"\x00\x3d"):
                raise ValueError(f"unexpected correction {frames}")
            print(f"PASS restored Fopen from {pc:#x}, owner {owner:#x}, no false exit")
        else:
            if (frames or set(calls) != {0x44c, 0x43d} or calls.count(0x44c) != 1
                    or owners != [[calls.index(0x44c), owner]]):
                raise ValueError(f"expected exactly one false exit {calls}, {owners}")
            print(f"REPRODUCED Fopen routed to Pterm, owner {owner:#x}, caller {pc:#x}")
        for link in (radio, wire):
            if link.send(["crash"])[1]["crash"] != {"present": False}:
                raise ValueError("exception after the supervisor-bit test")
        print("PASS later polls and both crash queries")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "guest"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--control", action="store_true")
    run(parser.parse_args())
