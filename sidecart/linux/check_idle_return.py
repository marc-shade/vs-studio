"""Replay the two final read-only GEM queries in a private Signal 6 guest.

The altered run changes a single bit at the last instant before TOS
restores the caller status. It must produce the recorded trace exception.
The clean run must keep both control links and GEM polling alive.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from ..tos_records import decode
from .check_accessory_pc import send
from .check_wait_copy import last_queries
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def observed(log, number):
    found = []
    with log.open() as stream:
        for line in stream:
            row = json.loads(line)
            page = row.get("message")
            if row.get("event") == "reply" and isinstance(page, dict) and "tos" in page:
                detail, raw = decode(page)
                if detail["number"] == number:
                    found.append(raw)
    if len(found) != 1:
        raise ValueError(f"expected one copy of TOS record {number}")
    return found[0]


def run(opts):
    target = observed(opts.incident, 30)
    if (target[68] != 9 or target[76:82].hex() != "8300000849ba"
            or target[64:68].hex() != "000085dc"):
        raise ValueError("incorrect idle exception")
    manifest = json.loads((opts.firmware / "build/guest.json").read_text())
    if (manifest["guest_sha256"] != "e2651ba85a68e285317baa17512d454380efa12aa9477006d02c5f91285f7a42"
            or sha256((opts.firmware/"build/drives-emulator.mdfw").read_bytes()).hexdigest()
            != manifest["plugin_sha256"]):
        raise ValueError("expected the captured Signal 6 boot ROM and its plugin")
    commands = last_queries(opts.incident)
    d = opts.work

    def wait_image(name):
        image = d / (name + ".bin")
        wait_for(lambda: image.exists() and image.stat().st_size == 1 << 20, 8, name)
        return image.read_bytes()

    with boot(opts, lambda root: root.is_dir()) as (master, net, codec):
        links = {"wifi_tx": Desktop(net, codec), "usb_tx": Desktop(master, codec)}
        for (token, (source, data)), link in zip(commands, links, strict=True):
            if source != link or data != codec.make_batch(token[:8], int(token[8:], 16), ["crash"]):
                raise ValueError("unexpected command or link in capture")
            send(links[source], codec, token, "crash")
        time.sleep(1.5)
        state = sample(master, {"diag": 1})
        lines = "cpureg\nsavebin before.bin #0 #1048576\n"
        if opts.change:
            (d / "save.ini").write_text("cpureg\nsavebin exception.bin #0 #1048576\n")
            lines += ("memwrite b $85dc $83\nsavebin changed.bin #0 #1048576\n"
                      "b pc = $fa13ca :once :trace :file save.ini\n")
        (d / "read.ini").write_text(lines)
        hatari_command(d/"hatari.fifo", "hatari-debug b pc = $fa1356 && d0 = $ffffffdf && "
                       "a7 = $85dc :once :trace :file read.ini")
        before = wait_image("before")
        if (before[0x85dc:0x85e2] != bytes.fromhex("0300000849b8")
                or before[0x849b6:0x849bc].hex() != "4e41508f4e75"
                or any(before[0x380:0x384])):
            raise ValueError("expected a clean Fopen return in the installed GEM accessory")
        if not opts.change:
            time.sleep(1)
            new = sample(master, {"diag": 1})
            if new["gem"]["polls"]["opens"] < state["gem"]["polls"]["opens"] + 3:
                raise ValueError("GEM failed to keep polling")
            for endpoint in links.values():
                if endpoint.send(["crash"])[1]["crash"]["present"]:
                    raise ValueError("fault on the unchanged path")
            print("PASS clean return, continued polls, two replies without exceptions")
            return
        changed = wait_image("changed")
        if changed != before[:0x85dc] + b"\x83" + before[0x85dd:]:
            raise ValueError("expected one changed bit in the status word")
        actual = wait_image("exception")[0x380:0x3ec]
        delta = [(i, a, b) for i, (a, b) in enumerate(zip(target, actual, strict=True)) if a != b]
        print("All differing bytes (offset, ST, guest)", delta)
        if (actual[:16] != target[:16] or actual[36:48] != target[36:48]
                or actual[56:82] != target[56:82]):
            raise ValueError("expected matching Fopen result, stack pointers, trace SR and PC")
        print("REPRODUCED vector 9 at $849ba with SR $8300 and matching stack pointers")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "incident"):
        parser.add_argument("--"+field, type=lambda p: Path(p).resolve(), required=True)
    parser.add_argument("--change", action="store_true")
    run(parser.parse_args())
