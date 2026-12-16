"""Replay the three idle exceptions in order on one private Signal 6 guest.

Each fault requires a separate deliberate edit. This gate confirms fault
reproduction and requires the terminal halt. It is never a recovery gate.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from .check_accessory_pc import send
from .check_idle_return import observed
from .check_wait_copy import last_queries
from .gem_cycle import hatari_command
from .private_guest import boot
from .test_supervision import wait_for


def run(args):
    firmware = args.firmware/"build"
    metadata = json.loads((firmware/"guest.json").read_text())
    if (sha256(args.tos.read_bytes()).hexdigest() !=
            "5003ba9cb0ff1af57163a1a2fbe78e61fa6a8781d9721917778eb1b608828b80"
            or metadata["guest_sha256"] !=
            "e2651ba85a68e285317baa17512d454380efa12aa9477006d02c5f91285f7a42"
            or sha256((firmware/"drives-emulator.mdfw").read_bytes()).hexdigest()
            != metadata["plugin_sha256"]):
        raise ValueError("requires the measured TOS ROM and Signal 6 guest")
    w = args.work
    targets = {f"fault{n}": observed(args.incident, n) for n in (30, 31, 32)}
    if ([x[68] for x in targets.values()] != [9, 4, 4]
            or targets["fault32"][76:82] != bytes.fromhex("230060fc5fcc")):
        raise ValueError("wrong three-fault incident")
    # Entries use (address, before, after). Save all RAM around every edit
    # and require that even the clock and stack change only by these bytes.
    stages = [
        ("rte", "pc = $fa1356 && d0 = $ffffffdf && a7 = $85dc",
         [(0x85dc, "03", "83")]),
        ("fault30", "pc = $fa13ca", []),
        ("stage", "pc = $83770 && a1 = $fc21e6", [(0x83778, "d080", "60fe")]),
        ("crc", "pc = $83778 && a1 = $fc21e6", [(0x70, "00fc0634", "00fc4634")]),
        ("vbl", "pc = $fc4634 && a7 = $8823a",
         [(0x83778, "60fe", "d080"), (0x70, "00fc4634", "00fc0634")]),
        ("fault31", "pc = $fa13ca", []),
        ("clock", "pc = $fc1fbc && a2 = $faa227 && d3 = #0",
         [(0x4d5c, "00", "60"), (0x4d5e, "1f", "5f")]),
        ("fault32", "pc = $fa13ca", []),
    ]

    def read(name):
        path = w / (name+".bin")
        wait_for(lambda: path.exists() and path.stat().st_size == 1048576, 38, "no "+name)
        return path.read_bytes()

    result = {}
    with boot(args, lambda root: root.is_dir()) as (fd, net, codec):
        desks = {"wifi_tx": Desktop(net, codec), "usb_tx": Desktop(fd, codec)}
        for (token, (source, data)), link in zip(last_queries(args.incident), desks, strict=True):
            if source != link or data != codec.make_batch(token[:8], int(token[8:], 16), ["crash"]):
                raise ValueError("expected the two captured read-only crash requests")
            send(desks[link], codec, token, "crash")
        time.sleep(1.5)
        arm = ""
        for name, cond, edits in reversed(stages):
            lines = ["cpureg", f"savebin {name}.bin #0 #1048576"]
            for addr, _, value in edits:
                size = {2: "b", 4: "w", 8: "l"}[len(value)]
                lines.append(f"memwrite {size} #{addr} #{int(value, 16)}")
            if edits:
                lines.append(f"savebin {name}-edited.bin #0 #1048576")
            (w/(name+".ini")).write_text("\n".join(lines)+"\n"+arm)
            arm = f"b {cond} :once :trace :file {name}.ini\n"
        hatari_command(w/"hatari.fifo", "hatari-debug "+arm.strip())
        for name, _, edits in stages:
            ram = read(name)
            if edits:
                expected = bytearray(ram)
                for addr, prior, new in edits:
                    if ram[addr:addr+len(prior)//2].hex() != prior:
                        raise ValueError(f"wrong initial data at {addr:#x}")
                    expected[addr:addr+len(new)//2] = bytes.fromhex(new)
                if read(name+"-edited") != expected:
                    raise ValueError(f"unexpected changes at {name}")
            if name == "rte" and (any(ram[0x380:0x384])
                                  or ram[0x85dc:0x85e2].hex() != "0300000849b8"):
                raise ValueError("missing clean Fopen return frame")
            if name == "vbl" and ram[0x8823a:0x88240].hex() != "230000083778":
                raise ValueError("VBL did not interrupt the CRC at the measured instruction")
            if name in targets:
                frame = ram[0x380:0x3ec]
                delta = [[i, a, b] for i, (a, b) in enumerate(zip(targets[name], frame, strict=True))
                         if a != b]
                result[name] = delta
                print(name, "differences (offset, ST, guest)", delta, flush=True)
                allowed = {11, 24, 25, 26, 27} if name == "fault32" else set()
                if any(i not in allowed for i, _, _ in delta):
                    raise ValueError("unexpected record differences")
        time.sleep(2)
    log = (w/"hatari.log").read_text(errors="replace")
    if ("PC=$fc4d8e" not in log or "Halt dialog" not in log
            or "00fc4634 4e75" not in log or "00fc1fbc 4e75" not in log):
        raise ValueError("expected both return instructions and the subsequent halt")
    (w/"differences.json").write_text(json.dumps(result, indent=2)+"\n")
    print("REPRODUCED three separate injected faults and a halted CPU. No recovery.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "incident"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    run(parser.parse_args())
