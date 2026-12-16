"""Reproduce the recorded 1040ST Studio instruction fault in two private Hatari boots."""
import argparse
import hashlib
import json
from pathlib import Path
import struct

from PIL import Image

from diagnostics.build_loadcheck import layout
from ..control import transact, wait_ready
from ..gem_control import Desktop
from ..tos_records import decode
from .check_tos_exits import history, observe
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def reference(args):
    physical = [decode(m) for line in args.log.read_bytes().splitlines()
                if "tos" in (m := json.loads(line).get("message", {}))]
    if len(physical) != 1:
        raise ValueError("select the trace containing just the Studio exit")
    fault, record = physical[0]
    program = (args.drive / "VSSTUDIO/VSTUDIO.PRG").read_bytes()
    if hashlib.sha256(program).hexdigest() != "f8d14e64cb1dc3faed5b64be7cbc6e439a93865dcb482395ea2727b3a9b18be0":
        raise ValueError("expected the 65,797-byte control build from the bench")
    if (fault["exception"], fault["instruction"], fault["sr"]) != (3, "6445", "0304"):
        raise ValueError("expected the retained Studio user-mode address error")
    entry = int(fault["observed_owner"], 16) + 256
    pc = int(fault["pc"], 16)
    if not 0x1000 <= entry < 0xe0000 or entry & 1 or pc - 2 - entry != 0x2dcc:
        raise ValueError("the observed owner and PC do not match protocol_service")
    if pc + 0x45 != int(fault["access"], 16):
        raise ValueError("incorrect odd branch target")
    text, data, _, relocs = layout(program)
    expected = bytearray(program[28:28+text+data])
    if expected[0x2dcc:0x2dd0] != bytes.fromhex("2445 60e4"):
        raise ValueError("wrong original instruction pair")
    if any(pos < 0x2dce and pos + 4 > 0x2dcc for pos in relocs):
        raise ValueError("a relocation overlaps the source instruction")
    for pos in relocs:
        word, = struct.unpack_from(">I", expected, pos)
        struct.pack_into(">I", expected, pos, word + entry)
    return record, entry, bytes(expected)


def match(args, change):
    physical, entry, expected = reference(args)
    work = args.work / ("changed" if change else "control")
    options = argparse.Namespace(**vars(args))
    options.work = work
    fifo = work / "hatari.fifo"

    def prepare(root):
        # Reserve zero-fill space in an emulator-only ACC copy to reproduce
        # the original Studio basepage without changing the PRG on disk.
        if args.padding:
            path = root / "GEMCTL.ACC"
            acc = bytearray(path.read_bytes())
            old, = struct.unpack_from(">I", acc, 10)
            struct.pack_into(">I", acc, 10, old + args.padding)
            path.write_bytes(acc)

    with boot(options, prepare) as (usb, net, codec):
        desktop = Desktop(usb, codec)
        if desktop.send(["crash"])[1]["crash"] != {"present": False}:
            raise ValueError("expected no previous exception")
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as studio:
            folder = root.crop((135, 119, 383, 128))
            label = studio.crop((355, 71, 422, 80))
        desktop.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, folder)
        desktop.send([f"dclick {x+306} {y-17}"])
        screen, (x, y) = wait_for_picture(fifo, work, label)
        screen.save(work / "before.png")
        actions = f"savebin original.bin #{entry} #{len(expected)}\n"
        if change:
            actions += f"memwrite b #{entry + 0x2dcc} $64\n"
        actions += f"savebin launch.bin #{entry} #{len(expected)}\n"
        (work / "entry.ini").write_text(actions)
        hatari_command(fifo, f"hatari-debug b pc = #{entry} :trace :once :file entry.ini")
        desktop.send([f"dclick {x+34} {y-17}"])
        launch = work / "launch.bin"
        wait_for(lambda: launch.exists() and launch.stat().st_size == len(expected), 15,
                 "Hatari never entered the program at the recorded address")
        if (work / "original.bin").read_bytes() != expected:
            raise ValueError("loaded TEXT or DATA differs before the first instruction")
        wanted = bytearray(expected)
        if change:
            wanted[0x2dcc] ^= 0x40
        if launch.read_bytes() != wanted:
            raise ValueError("unexpected difference in the launch image")
        print(work.name, len(expected), "relocated bytes compared before entry", hex(entry), flush=True)
        if change:
            raw = observe(fifo, work, 3)
            # D3 is the current hz_200 read by studio_tick, which changes
            # with the launch time. Compare every other byte including SSP.
            diffs = [i for i, (a, b) in enumerate(zip(physical, raw, strict=True)) if a != b]
            print("different offsets", diffs, "D3", physical[16:20].hex(), raw[16:20].hex())
            if any(i not in range(16, 20) for i in diffs):
                raise ValueError("exception disagrees outside the guest timer register")
            opens = sample(usb, {"diag": 1})["gem"]["polls"]["opens"]
            wait_for(lambda: sample(usb, {"diag": 1})["gem"]["polls"]["opens"] > opens,
                     8, "GEM did not resume polling after the exception")
            desktop.send(["hello"])
            seq = sample(usb, {"diag": 1})["drive_seq"]
            captured, _, _ = history(usb, work / "history.jsonl", seq)
            if len(captured) != 1 or captured[0][1:] != (entry - 256, 1, raw):
                raise ValueError("cartridge record differs from the debugger")
            print("matched retained address error, GEM answered after return")
        else:
            if wait_ready(net)["page"] != "Tracks":
                raise ValueError("Studio did not start")
            for port, opcode, page in ((usb, "A", "Arrange"), (net, "T", "Tracks")):
                if transact(port, opcode, (), 6)["page"] != page:
                    raise ValueError(f"missing {page}")
            reply = transact(net, "K", [ord("q")], 6)
            if reply.get("prompt") == "exit":
                transact(usb, "K", [ord("y")], 6)
            if desktop.send(["crash"])[1]["crash"] != {"present": False}:
                raise ValueError("exception after normal exit")
            print("Tracks, Arrange, Tracks and clean return to GEM")
        video_frame(fifo, work).save(work / "after.png")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("bench", "work", "drive", "disk", "hatari", "tos", "seed", "firmware",
                 "reference", "studio-reference", "log"):
        parser.add_argument("--" + flag, required=True, type=lambda path: Path(path).resolve())
    parser.add_argument("--padding", type=lambda value: int(value, 0), required=True,
                        help="extra ACC BSS in bytes for the private guest")
    args = parser.parse_args()
    if not 0 <= args.padding < 0x80000 or args.padding & 1:
        parser.error("expected an even padding below 512 KiB")
    args.work.mkdir(mode=0o700, parents=True, exist_ok=False)
    match(args, False)
    match(args, True)
    print("PASS sealed program image, normal control and one-bit RAM substitution in Hatari")
