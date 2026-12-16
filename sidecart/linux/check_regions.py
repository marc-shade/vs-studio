"""Distinguish identical stale folder headings using the guest's own AES readout.

Requires a fresh Hatari with its own disk and no external target. Each state
change is a debugger edit to that instance. The unmodified guest's responses
must agree with independent RAM reads before any operation is accepted.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import struct
import time

from PIL import Image

from ..gem_control import Desktop
from .check_redraw import HEADER, WORK, TOS, pixels, require
from .gem_cycle import hatari_command, video_frame
from .private_guest import boot
from .test_supervision import wait_for

NORMAL = (64, 16, 562, 154)
CLIP = (0, 11, 640, 189)
NODES = {0x8ec6: "first", 0x8ed2: "second"}


def measure(ram):
    """Independent interpretation of the bytes from the Hatari debugger."""
    freeze, = struct.unpack_from(">H", ram, 0xa0be)
    top, = struct.unpack_from(">h", ram, 0x7370)
    desk = struct.unpack_from(">4h", ram, 0x7042)
    flags, = struct.unpack_from(">H", ram, 0x9c6e)
    ptr, = struct.unpack_from(">I", ram, 0x9c9e)
    state = dict(freeze=freeze, top=top, desk=list(desk), flags=flags, region="empty" if not ptr
                 else NODES.get(ptr, "unknown"), area=None, more=None)
    if ptr in NODES:
        link, *bounds = struct.unpack_from(">I4h", ram, ptr)
        state.update(area=bounds, more=bool(link))
    return state, ptr


def run(args):
    require(sha256(args.tos.read_bytes()).hexdigest() == TOS, "wrong TOS")
    work = args.work
    fifo = work/"hatari.fifo"
    with Image.open(args.root_reference) as src, Image.open(args.folder_reference) as dst:
        require(src.size == dst.size == (640, 200), "wrong reference mode")
        root = src.convert("RGB")
        folder = dst.convert("RGB")
        require(pixels(root, WORK) != pixels(folder, WORK), "one reference used for both states")

    def edit(tag, writes=()):
        # One debugger script per transition. Capture after the last write.
        script = work/(tag+".ini")
        target = work/(tag+".bin")
        script.write_text("".join(f"memwrite {width} #{where} #{value}\n"
                                  for width, where, value in writes) +
                          f"savebin {target.name} #0 #1048576\n")
        hatari_command(fifo, "hatari-debug parse "+script.name)
        wait_for(lambda: target.exists() and target.stat().st_size == 1048576, 5, "no RAM snapshot")
        return measure(target.read_bytes())

    def observed(tag, writes=(), *, deny=True):
        state, head = edit(tag, writes)
        sample = wifi.frame(region=True)
        require(sample["frame"] == state, f"{tag}: reply differs from live RAM {sample}, {state}")
        events.write(json.dumps(dict(tag=tag, ack=sample))+"\n")
        if deny:
            try:
                usb.frame(repaint=True)
            except ValueError as exc:
                require("repaint refused" in str(exc), f"{tag}: unexpected operator error {exc}")
            else:
                raise ValueError(f"{tag}: operator attempted unsafe refresh")
            try:
                usb.send(["repaint"])
            except RuntimeError as exc:
                require("(1, 'state')" in str(exc), f"{tag}: unexpected guest refusal {exc}")
            else:
                raise ValueError(f"{tag}: guest accepted unsafe refresh")
            require((state, head) == edit(tag+"-after"), f"{tag}: fields changed on refusal")
        return state, head

    def open_root(tag):
        usb.send(["dclick 34 120"])
        wait_for(lambda: pixels(video_frame(fifo, work), WORK) == pixels(root, WORK), 12, "no root")
        state, ptr = observed(tag)
        require(state["top"] == 1 and state["flags"] == 1 and not state["freeze"]
                and state["desk"] == list(CLIP) and state["area"] == list(NORMAL)
                and state["more"] is False and ptr in NODES, f"unexpected root {state}")
        return ptr

    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (serial, tls, codec), \
            (work/"observations.jsonl").open("x", buffering=1) as events:
        usb, wifi = Desktop(serial, codec), Desktop(tls, codec)
        time.sleep(.7)
        desktop, _ = observed("desktop")
        require(desktop["top"] == -1, "expected empty desktop")
        open_root("first")
        wifi.send(["click 76 21 l"])
        time.sleep(1)
        closed, _ = observed("closed")
        require(closed["top"] == -1, "window did not close")
        ptr = open_root("again")
        # Each combined state has a real freeze. Neither side may repaint it.
        frozen = ("w", 0xa0be, 1)
        observed("missing", [frozen, ("l", 0x9c9e, 0)])
        observed("unrecognized", [("l", 0x9c9e, 1)])
        observed("linked", [("l", 0x9c9e, ptr), ("l", ptr, 1)])
        observed("flags", [("l", ptr, 0), ("w", 0x9c6e, 0)])
        observed("shifted", [("w", 0x9c6e, 1), ("w", ptr+6, 38), ("w", ptr+10, 132)])
        observed("restricted", [("w", ptr+6, 16), ("w", ptr+10, 154),
                                ("w", 0x7044, 38), ("w", 0x7048, 162)])
        observed("unknown-freeze", [("w", 0x7044, 11), ("w", 0x7048, 189), ("w", 0xa0be, 2)])
        changes = {"freeze": [frozen],
                   "clip": [("w", 0xa0be, 0), ("w", 0x7044, 38), ("w", 0x7048, 162)],
                   "area": [("w", 0xa0be, 0), ("w", ptr+6, 38), ("w", ptr+10, 132)]}
        start, _ = observed("cause", changes[args.case], deny=args.case != "freeze")
        initial = video_frame(fifo, work)
        usb.send(["dclick 392 54"])
        wait_for(lambda: pixels(video_frame(fifo, work), WORK) == pixels(folder, WORK), 12, "no icons")
        time.sleep(.8)
        stale = video_frame(fifo, work)
        stale.save(work/"stale.png")
        require(pixels(stale, HEADER) == pixels(initial, HEADER) != pixels(folder, HEADER),
                "no stale heading")
        require(pixels(stale, WORK) == pixels(folder, WORK), "wrong work area")
        after, _ = observed("stale", deny=args.case != "freeze")
        require(start == after, "window state changed at folder open")
        if args.case == "freeze":
            require(usb.frame(repaint=True)["frame"]["freeze"] == 0, "redraw flag stayed on")
            wait_for(lambda: pixels(video_frame(fifo, work), HEADER) == pixels(folder, HEADER),
                     8, "incorrect repaint")
            observed("cleared")
        else:
            require(pixels(video_frame(fifo, work), HEADER) == pixels(stale, HEADER),
                    "refusal changed the heading")
        for link in (usb, wifi):
            require(link.send(["crash"])[1]["crash"] == {"present": False}, "saved exception")
        print(f"PASS {args.case} region matches RAM, redraw refusals on operator and guest, "
              "title and icons checked, no saved exception")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for opt in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari",
                "root-reference", "folder-reference"):
        cli.add_argument("--"+opt, type=lambda s: Path(s).resolve(), required=True)
    cli.add_argument("--case", choices=("freeze", "clip", "area"), required=True)
    run(cli.parse_args())
