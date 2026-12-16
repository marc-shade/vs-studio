"""Distinguish failed GEMDOS dispatches from real exits in a private Hatari guest.

The control must reproduce the false exit. The guarded image must correct
the same single errors. Nothing connects to a physical USB or Wi-Fi port.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import time

from PIL import Image

from ..gem_control import Desktop
from .gem_cycle import hatari_command, sample
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"
    rom = args.guest.read_bytes()
    manifest = json.loads((args.firmware / "build/guest.json").read_text())
    if (manifest["guest_sha256"] != hashlib.sha256(rom).hexdigest()
            or bool(manifest.get("trap_check")) == args.control):
        raise ValueError("guest or comparison mode differs from plugin")
    # The debugger cannot read this cartridge window directly. Decode the
    # matching linked lookup and table from the verified plugin input.
    signature = bytes.fromhex("4e68 3010 600e 302f 0006 4a78 059e 6704 302f 0008")
    if rom.count(signature) != 1:
        raise ValueError("unknown GEMDOS dispatcher")
    user = 0xfa0000 + rom.index(signature)
    index = user + 32
    table = index - 0xfa0000 + 8
    if rom[table-8:table-4] != bytes.fromhex("203b 0006"):
        raise ValueError("index not at expected instruction")
    pterm = struct.unpack_from(">I", rom, table)[0]
    fopen = struct.unpack_from(">I", rom, table+4*0x3d)[0]

    def change(label, condition, action):
        # Require a RAM snapshot from the actual breakpoint. Merely arming
        # a condition that never fires must not produce a passing run.
        (work / (label+".ini")).write_text(
            f"cpureg\nsavebin {label}.bin #0 #1048576\n{action}\ncpureg\n")
        hatari_command(fifo, f"hatari-debug b {condition} :once :trace :file {label}.ini")

    def saved(label):
        path = work/(label+".bin")
        wait_for(lambda: path.exists() and path.stat().st_size == 1 << 20, 6,
                 f"{label} breakpoint did not fire")
        return path.read_bytes()

    with boot(args, lambda root: root.is_dir()) as (fd, net, codec):
        usb, radio = Desktop(fd, codec), Desktop(net, codec)
        cursor = sample(fd, {"diag": 1})["drive_seq"]

        def read_log(label):
            nonlocal cursor
            head = sample(fd, {"diag": 1})
            calls, pages, frames, owners = [], [], [], []
            while cursor < head["drive_seq"]:
                page = sample(fd, {"diag": 2, "after": cursor})
                if (page["lost"] or page.get("tos") or not page["calls"]
                        or page["through"] != cursor + len(page["calls"])):
                    raise ValueError(f"discontinuity or exception {page}")
                pages.append(page)
                cursor = page["through"]
                frames.extend([[len(calls)+i, *fields] for i, *fields in page.get("frames", [])])
                owners.extend([[len(calls)+i, addr] for i, addr in page["pterm_owners"]])
                calls.extend(c for ms, c in page["calls"])
            (work / (label+".json")).write_text(json.dumps(pages, indent=2)+"\n")
            print(label, len(calls), "dispatches, owners", owners, "frames", frames, flush=True)
            return calls, owners, frames

        def expect(label, op, rejected=False):
            ram = saved(label)
            time.sleep(.6)
            calls, owners, frames = read_log(label)
            if ram[0x380:0x384] != bytes(4):
                raise ValueError(f"saved exception at {label} entry")
            if args.control:
                owner = struct.unpack_from(">I", ram, 0x602c)[0]
                if (not owner or len(owners) != 1 or owners[0][1] != owner
                        or calls.count(0x44c) != 1 or calls[owners[0][0]] != 0x44c
                        or frames or 0x482 in calls):
                    raise ValueError("expected one spurious desktop exit in control")
                return
            if owners or 0x44c in calls or calls.count(0x482) != 1 or len(frames) != 1:
                raise ValueError("missing frame or unexpected process exit")
            off, kind, pc, sr, actual, pointer = frames[0]
            if not (2 <= pc < len(ram) and 2 <= pointer < len(ram)-1 and calls[off] == 0x482):
                raise ValueError(f"invalid frame {frames[0]}")
            if ram[pc-2:pc] != bytes.fromhex("4e41") or sr & 0x2000:
                raise ValueError("return PC does not follow an accessory GEMDOS trap")
            if rejected:
                if kind != 3:
                    raise ValueError("disagreeing argument pointers accepted")
            elif (kind != 2 or actual != op or int.from_bytes(ram[pointer:pointer+2], "big") != op
                  or calls[off+1:off+2] != [0x400+op]):
                raise ValueError(f"failed to issue verified opcode {op:#x} after correction")

        time.sleep(1.4)
        calls, owners, frames = read_log("idle")
        if len(calls) < 3 or set(calls) != {0x43d} or owners or frames:
            raise ValueError("unstable baseline")
        for label, condition, action in (
                ("index", f"pc = #{index} && d0 & $ffff = $f4", "cpureg d0=$0"),
                ("super", f"pc = #{user}", f"cpureg pc=0x{user+6:x}"),
                ("slot", f"pc = #{index+4} && d0 = #{fopen}", f"cpureg d0=0x{pterm:x}")):
            change(label, condition, action)
            expect(label, 0x3d)
            if radio.send(["crash"])[1]["crash"]["present"]:
                raise ValueError("GEM exception after lookup change")
            read_log(label+"-return")
        if not args.control:
            # Wrong handler followed by disagreement between A0 and USP.
            change("decline", f"pc = #{pterm}", "cpureg a0=$1000")
            change("wrong", f"pc = #{index} && d0 & $ffff = $f4", "cpureg d0=$0")
            saved("wrong")
            expect("decline", None, True)
            if not usb.send(["hello"])[1]["version"]:
                raise ValueError("no GEM status after refusing the frame")
            read_log("decline-return")
        with Image.open(args.reference) as ref, Image.open(args.studio_reference) as example:
            label = ref.crop((135, 119, 383, 128))
            icon = example.crop((355, 71, 422, 80))
        usb.send(["dclick 34 120"])
        screen, (x, y) = wait_for_picture(fifo, work, label)
        screen.save(work/"root.png")
        radio.send([f"dclick {x+306} {y-17}"])
        screen, _ = wait_for_picture(fifo, work, icon)
        screen.save(work/"folder.png")
        calls, owners, frames = read_log("folders")
        if calls.count(0x44e) != 2 or owners or frames:
            raise ValueError("expected two clean directory enumerations")
        change("rename", f"pc = #{index} && d0 & $ffff = $158", "cpureg d0=$0")
        failed = False
        try:
            token, ack = usb.send(["shot"])
        except RuntimeError as exc:
            if str(exc) != "Atari rejected command (1, 'shot')":
                raise
            failed = True
        if failed != args.control:
            raise ValueError(f"unexpected screen result, error={failed}")
        expect("rename", 0x56)
        if not failed:
            snap = usb.fetch(token, "screen", 32034)
            if snap != (work/"sd/hd/REMOTE/SCREEN.PI").read_bytes():
                raise ValueError("screen data differs from committed file")
        if radio.send(["crash"])[1]["crash"]["present"]:
            raise ValueError("TOS reported an exception")
        print("REPRODUCED false Pterm and rejected shot" if args.control
              else "PASS checked Fopen, refused an inconsistent frame and restored the screen rename")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("hatari", "disk", "drive", "seed", "bench", "firmware", "reference",
                  "studio-reference", "work", "tos", "guest"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--control", action="store_true",
                        help="require the earlier unguarded fault in Signal 6")
    run(parser.parse_args())
