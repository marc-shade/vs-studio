"""Trigger two real TOS exceptions inside Hatari and check the independent drive trace."""
import argparse
import json
from pathlib import Path
import struct
import subprocess
import time

from PIL import Image

from ..debug_log import DriveHistory
from ..gem_control import Desktop
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def add_programs(root):
    """Compile tiny programs for this private emulator copy only."""
    dest = root / "VSSTUDIO"
    if sorted(p.name for p in dest.iterdir()) != ["CRASHVW.TOS", "VSTUDIO.PRG", "VSTUDIO.RSC"]:
        raise ValueError("use the three-file Studio folder from the bench copy")
    work = root.parent.parent
    for name, instruction in (("XBUS", "move.w 0xfffffe,%d0"),
                              ("YILL", "illegal"), ("ZEXIT", "nop")):
        src = work / (name + ".S")
        src.write_text(f".text\n\t{instruction}\n\tclr.w -(%sp)\n\ttrap #1\n")
        obj, raw = src.with_suffix(".o"), src.with_suffix(".bin")
        subprocess.run(["m68k-linux-gnu-as", "-m68000", src, "-o", obj], check=True)
        subprocess.run(["m68k-linux-gnu-objcopy", "-j", ".text", "-O", "binary", obj, raw], check=True)
        code = raw.read_bytes()
        with (dest / (name + ".PRG")).open("xb") as stream:
            stream.write(struct.pack(">H6IH", 0x601a, len(code), 0, 0, 0, 0, 0, 1) + code)


def observe(fifo, work, vector):
    def take():
        path = work / f"ram-{time.monotonic_ns()}.bin"
        hatari_command(fifo, f"hatari-debug savebin {path.name} $380 #108")
        wait_for(lambda: path.exists() and path.stat().st_size == 108, 2, "no debugger snapshot")
        data = path.read_bytes()
        if data[:4] == bytes.fromhex("12345678") and data[68] == vector:
            return data
        return None

    data = wait_for(take, 12, f"no TOS vector {vector} in Hatari RAM")
    (work / f"vector-{vector}.bin").write_bytes(data)
    return data


def history(port, path, through):
    tracker = DriveHistory()
    cursor = tracker.request_after({"diag": 1, "drive_seq": through})
    captures = []
    lost = 0
    exits = 0
    with path.open("x") as log:
        while cursor is not None:
            page = sample(port, {"diag": 2, "after": cursor})
            print(json.dumps(page), file=log, flush=True)
            lost += page["lost"]
            if page["through"] != cursor + page["lost"] + len(page["calls"]):
                raise ValueError("gap in drive sequence")
            exits += len(page["pterm_owners"])
            if "tos" in page:
                if (len(page["calls"]) != 1 or page["calls"][0][1] != 0x44c or
                        len(page["pterm_owners"]) != 1 or page["pterm_owners"][0][0] != 0
                        or not page["pterm_owners"][0][1]):
                    raise ValueError("record detached from its Pterm owner")
                captures.append((page["through"], page["pterm_owners"][0][1],
                                 page["tos"]["number"], bytes.fromhex(page["tos"]["hex"])))
            cursor = tracker.request_after(page)
    if tracker.cursor < through:
        raise ValueError("short diagnostic history")
    return captures, lost, exits


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"
    with boot(args, add_programs) as (master, tls, codec):
        desk = Desktop(master, codec)
        if desk.send(["crash"])[1]["crash"]["present"]:
            raise ValueError("expected a clean boot")
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as studio:
            root_text = root.crop((135, 119, 383, 128))
            name = studio.crop((355, 71, 422, 80))
        desk.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, root_text)
        desk.send([f"dclick {x+306} {y-17}"])
        frame, (x, y) = wait_for_picture(fifo, work, name)
        frame.save(work / "programs.png")
        expected = []
        for column, vector in ((2, 2), (3, 4), (4, None)):
            start = sample(master, {"diag": 1})["drive_seq"]
            desk.send([f"dclick {x+34+column*72} {y-17}"])
            if vector:
                expected.append(observe(fifo, work, vector))
            wait_for(lambda: sample(master, {"diag": 1})["drive_seq"] >= start + 25, 12,
                     "program load and return made no progress")
            wait_for_picture(fifo, work, name)
            desk.send(["hello"])
            video_frame(fifo, work).save(work / f"after-{column}.png")
        head = sample(master, {"diag": 1})["drive_seq"]
        before, _, exits = history(master, work / "usb-before.jsonl", head)
        if [c[3] for c in before] != expected or [c[2] for c in before] != [1, 2] or exits < 3:
            raise ValueError(f"Pterm records differ from memory, {len(before)} snapshots, {exits} exits")
        wait_for(lambda: sample(master, {"diag": 1})["drive_seq"] > head + 128,
                 55, "drive history did not wrap")
        high = sample(master, {"diag": 1})["drive_seq"]
        for label, port in (("usb", master), ("wifi", tls)):
            after, lost, _ = history(port, work / f"{label}-after.jsonl", high)
            if not lost or after != before:
                raise ValueError(f"{label} failed to recover the retained records")
            print(f"PASS {label} after history wrap, {lost} older drive calls unavailable,",
                  "vectors 2 and 4 matched all 108 bytes each, clean exit added no duplicate")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work",
                 "reference", "studio-reference"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    run(parser.parse_args())
