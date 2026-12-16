"""Exercise the combined TOS 1.00, drive-dispatch and idle guards in one guest.

Run in a private Hatari only. Each injection is conditional on a known Fopen,
Fclose or Frename. Read the live AES markers to locate GEMDRIVE's two copies.
Require both drive traces and complete snapshots, including the word at fetch.
"""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import time

from ..gem_control import Desktop
from .check_idle_guard import site
from .check_wait_copy import locations
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def linked(args):
    raw = args.guest.read_bytes()
    firmware = args.firmware / "build"
    meta = json.loads((firmware / "guest.json").read_text())
    if (not meta.get("idle_guard") or not meta.get("trap_check")
            or hashlib.sha256(raw).hexdigest() != meta["guest_sha256"]
            or hashlib.sha256((firmware / "drives-emulator.mdfw").read_bytes()).hexdigest()
            != meta["plugin_sha256"]):
        raise ValueError("combined build and plugin required")
    index = site(raw, "d040 d040 203b 0006 6000 0162", 4)
    table = index - 0xfa0000 + 8
    pterm = struct.unpack_from(">I", raw, table)[0]
    if pterm != struct.unpack_from(">I", raw, table + 4*0x4c)[0]:
        raise ValueError("unexpected exit table")
    return raw, index, pterm


def buffers(ram):
    anchors = [i for i in range(0x800, 0x78000, 2) if ram[i:i+4] == b"MS03"
               and ram[i+2052:i+2056] == b"AES3"]
    if (len(anchors) != 1 or any(ram[0x380:0x384])
            or ram[0x42e:0x432].hex() != "00100000" or ram[0x436:0x43a].hex() != "000f8000"):
        raise ValueError("wrong guest geometry, damaged stack markers or TOS exception")
    first = anchors[0] + 2056 + 1024
    screen = int.from_bytes(ram[0x44e:0x452], "big")
    if screen & 255 or not first+72 <= screen <= 0x80000 - 32000:
        raise ValueError("screen is not clear of GEMDRIVE or outside the lower bank")
    return first, first+36


def run(args):
    raw, index, pterm = linked(args)
    fifo = args.work / "hatari.fifo"
    baseline = None

    def capture(label, condition, instructions=""):
        path = args.work / (label+".ini")
        path.write_text(f"cpureg\nsavebin {label}.bin #0 #1048576\n{instructions}\n")
        hatari_command(fifo, f"hatari-debug b {condition} :once :trace :file {path.name}")

    def image(label):
        path = args.work / (label+".bin")
        wait_for(lambda: path.exists() and path.stat().st_size == 1 << 20,
                 9, f"no complete {label} snapshot")
        data = path.read_bytes()
        if baseline is not None and buffers(data) != baseline:
            raise ValueError(f"buffer location changed at {label}")
        return data

    with boot(args, lambda root: root.is_dir()) as (usb, net, codec):
        wire, radio = Desktop(usb, codec), Desktop(net, codec)
        if not wire.send(["hello"])[1]["version"]:
            raise ValueError("missing initial GEM response")
        cursor = sample(usb, {"diag": 1})["drive_seq"]

        def log(label):
            nonlocal cursor
            stop = sample(usb, {"diag": 1})["drive_seq"]
            calls, frames, pages = [], [], []
            while cursor < stop:
                page = sample(usb, {"diag": 2, "after": cursor})
                if (page["lost"] or page.get("tos") or page["pterm_owners"]
                        or not page["calls"] or page["through"] != cursor + len(page["calls"])):
                    raise ValueError(f"exception, false exit or missing drive history at {label}")
                frames.extend([[len(calls)+i, *f] for i, *f in page.get("frames", [])])
                calls.extend(c for _, c in page["calls"])
                pages.append(page)
                cursor = page["through"]
            if 0x44c in calls or calls.count(0x482) != len(frames):
                raise ValueError(f"unexpected exit or incomplete debug report at {label}")
            (args.work / (label+".json")).write_text(json.dumps(pages, indent=2)+"\n")
            return calls, frames

        lookup = f"pc = #{index} && d0 & $ffff = $f4"
        capture("baseline", lookup)
        baseline = buffers(image("baseline"))
        time.sleep(.9)
        calls, frames = log("baseline")
        if len(calls) < 3 or set(calls) != {0x43d} or frames:
            raise ValueError(f"expected clean idle polling {calls}")
        print("Verified private stack and wait destinations", *map(hex, baseline), flush=True)

        for name, offset, write in (("open", 0, True), ("compare", 10, True),
                                    ("rts", 30, True), ("close", 0, False)):
            pc, routine = locations(raw, write)
            dest = baseline[write]
            op = 0x43d if write else 0x43e
            addr = dest + offset
            # Only flip the high data bit in one word of a completed copy.
            word = int.from_bytes(routine[offset:offset+2], "big") ^ 0x4000
            capture(name+"-fetch", f"pc = #{dest} && d0 & $ffff = #{op}")
            capture(name, f"pc = #{pc} && d0 & $ffff = #{op}",
                    f"memwrite w #{addr} #{word}\nsavebin {name}-edited.bin #0 #1048576")
            if not write and not radio.send(["hello"])[1]["version"]:
                raise ValueError("no reply after Fclose")
            before, edited, after = (image(name+s) for s in ("", "-edited", "-fetch"))
            if (before[dest:dest+len(routine)] != routine
                    or edited != before[:addr]+bytes([before[addr] ^ 0x40])+before[addr+1:]
                    or after[dest:dest+len(routine)] != routine):
                raise ValueError(f"expected exactly one bit changed and repaired at {addr:#x}")
            time.sleep(.9)
            calls, frames = log(name)
            if (frames or calls.count(0x43d) < 3 or write and set(calls) != {0x43d}
                    or not write and (0x43e not in calls or calls.count(0x456) != 1)):
                raise ValueError(f"unexpected {name} calls {calls}")
            print(f"PASS {name}, D14 at {addr:#x} repaired before fetch", flush=True)

        # Corrupt the handler selection only. The guest's real argument
        # bytes must select the recovery or be refused on disagreement.
        for name, op in (("misroute", 0x3d), ("decline", None), ("rename", 0x56)):
            if op is None:
                capture("disagree", f"pc = #{pterm}", "cpureg a0=$1000")
            trap = lookup if op != 0x56 else f"pc = #{index} && d0 & $ffff = $158"
            capture(name, trap, "cpureg d0=$0")
            if op == 0x56:
                token, _ = wire.send(["shot"])
                if wire.fetch(token, "screen", 32034) != (args.work/"sd/hd/REMOTE/SCREEN.PI").read_bytes():
                    raise ValueError("screen reply differs from completed file")
            before = image(name)
            if op is None:
                image("disagree")
            time.sleep(.9)
            calls, frames = log(name)
            if len(frames) != 1 or calls.count(0x43d) < 3:
                raise ValueError(f"missing correction or stalled polls {frames}, {calls}")
            pos, kind, pc, sr, actual, pointer = frames[0]
            if (calls[pos] != 0x482 or sr & 0x2000 or pc < 2
                    or before[pc-2:pc] != bytes.fromhex("4e41")):
                raise ValueError(f"incorrect trap evidence {frames}")
            if op is None:
                if kind != 3 or actual != 0xffff or set(calls) != {0x482, 0x43d}:
                    raise ValueError("accepted disagreement between saved pointers")
            elif (kind != 2 or actual != op or calls[pos+1:pos+2] != [0x400+op]
                  or before[pointer:pointer+2] != op.to_bytes(2, "big")):
                raise ValueError(f"wrong operation restored {frames}")
            print("PASS", name, frames[0], flush=True)

        for link in (wire, radio):
            if link.send(["crash"])[1]["crash"]["present"]:
                raise ValueError("TOS reports an exception")
        _, frames = log("final")
        if frames:
            raise ValueError("unexpected additional correction")
        print("PASS both links replied without a TOS exception or process exit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "guest"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    run(parser.parse_args())
