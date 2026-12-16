"""Distinguish status changes during a GEM open from existing and late trace bits.

Use only with the separate TOS 1.00 bank-screen image and the measured
desktop. The negative cases intentionally reach the TOS trace handler.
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
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def site(rom, signature, offset=0):
    sequence = bytes.fromhex(signature)
    if rom.count(sequence) != 1:
        raise ValueError(f"unexpected number of {signature} sites")
    return 0xfa0000 + rom.index(sequence) + offset


def run(args):
    target = observed(args.incident, 30)
    queries = last_queries(args.incident)
    d = args.work
    raw = args.guest.read_bytes()
    meta = json.loads((args.firmware / "build/guest.json").read_text())
    if (sha256(raw).hexdigest() != meta["guest_sha256"] or not meta.get("idle_guard")
            or sha256((args.firmware/"build/drives-emulator.mdfw").read_bytes()).hexdigest()
            != meta["plugin_sha256"]):
        raise ValueError("selected Idle build does not match the guest")
    start = site(raw, "226f003a 7e00 0c6903000004", 6)
    dispatch = site(raw, "2f09 2f07 4687 2f07 3c3c0005", 8)
    rte = site(raw, "4cdf3ffe 2e6f0002 2c5f 4e73", 10)
    index = raw.index(bytes.fromhex("203b0006"), 0x1000, 0x1300)
    pterm = int.from_bytes(raw[index+8:index+12], "big")
    negative = args.case in ("existing", "late")

    def read(name):
        image = d / (name + ".bin")
        wait_for(lambda: image.exists() and image.stat().st_size == 1 << 20, 9,
                 f"no {name} breakpoint")
        return image.read_bytes()

    with boot(args, lambda root: root.is_dir()) as (fd, net, codec):
        links = {"wifi_tx": Desktop(net, codec), "usb_tx": Desktop(fd, codec)}
        for (token, (link, payload)), expected in zip(queries, links, strict=True):
            if link != expected or payload != codec.make_batch(token[:8], int(token[8:], 16), ["crash"]):
                raise ValueError("unexpected RC1 input")
            send(links[link], codec, token, "crash")
        time.sleep(1.2)
        # Write only inside this private guest. Require an unmodified
        # snapshot of every stage as well as the precise one-byte change.
        chain = [
            ("existing", start, " && a1 = $85d8"),
            ("during", dispatch, ""),
            ("late", rte, " && a7 = $85dc && d0 = $ffffffdf"),
        ]
        if negative:
            chain.append(("exception", pterm, ""))
        arm = ""
        for name, pc, extra in reversed(chain):
            change = ""
            if name == args.case:
                change = "memwrite b $85dc $83\nsavebin changed.bin #0 #1048576\n"
            (d/(name+".ini")).write_text(f"cpureg\nsavebin {name}.bin #0 #1048576\n{change}{arm}")
            arm = f"b pc = ${pc:x}{extra} :once :trace :file {name}.ini\n"
        cursor = sample(fd, {"diag": 1})["drive_seq"]
        hatari_command(d/"hatari.fifo", "hatari-debug " + arm.strip())
        stages = {name: read(name) for name, _, _ in chain}
        before = stages["existing"]
        pc = int.from_bytes(before[0x85de:0x85e2], "big")
        if (before[0x85dc:0x85de].hex() != "0300" or any(before[0x380:0x384])
                or before[pc-2:pc+4].hex() != "4e41508f4e75"
                or int.from_bytes(before[0x44e:0x452], "big") != 0xae00):
            raise ValueError("expected untraced Fopen in the bank-screen desktop")
        if args.case != "clean":
            original = stages[args.case]
            if (original[0x85dc] != 3 or read("changed") !=
                    original[:0x85dc] + b"\x83" + original[0x85dd:]):
                raise ValueError("wrong injected change")
        for name in ("during", "late"):
            state = stages[name]
            sr = b"\x83\x00" if args.case == "existing" else b"\x03\x00"
            if state[0x85dc:0x85e2] != sr + pc.to_bytes(4, "big"):
                raise ValueError(f"unexpected saved frame at {name}")
        if negative:
            saved = stages["exception"][0x380:0x3ec]
            if (saved[68] != 9 or saved[76:78] != target[76:78]
                    or int.from_bytes(saved[78:82], "big") != pc + 2
                    or saved[4:8] != target[4:8]):
                raise ValueError("expected a genuine trace outside the guarded interval")
            print(f"REPRODUCED {args.case} trace at {pc+2:#x}, outside the correction window")
            return
        time.sleep(1.2)
        stop = sample(fd, {"diag": 1})["drive_seq"]
        calls, frames, pages = [], [], []
        while cursor < stop:
            page = sample(fd, {"diag": 2, "after": cursor})
            if (page["lost"] or page.get("tos") or not page["calls"]
                    or page["through"] != cursor + len(page["calls"])):
                raise ValueError(f"incomplete drive log {page}")
            pages.append(page)
            frames.extend([[len(calls) + i, *fields] for i, *fields in page.get("frames", [])])
            calls.extend(op for _, op in page["calls"])
            cursor = page["through"]
        (d/"polls.json").write_text(json.dumps(pages, indent=2)+"\n")
        if args.case == "during":
            if calls.count(0x482) != 1:
                raise ValueError(f"expected one correction notification {calls}")
            ix = calls.index(0x482)
            if not ix or calls[ix-1] != 0x43d or frames != [[ix, 4, pc, 0x8300, 0x3d, 0x85dc]]:
                raise ValueError(f"unexpected correction frame {frames}")
        elif 0x482 in calls or frames:
            raise ValueError("correction on a clean open")
        if set(calls) - {0x43d, 0x482} or calls.count(0x43d) < 4:
            raise ValueError(f"polling changed after status check {calls}")
        for client in links.values():
            if client.send(["crash"])[1]["crash"]["present"]:
                raise ValueError("saved fault after return to GEM")
        print(f"PASS {args.case}, {calls.count(0x43d)} polls, {len(frames)} corrections, "
              f"PC {pc:#x}, no fault over Wi-Fi or USB")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari",
                  "incident", "guest"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--case", choices=("clean", "during", "existing", "late"), required=True)
    run(parser.parse_args())
