"""Check two upper-memory layouts against the physical incident in Hatari."""
import argparse
from pathlib import Path
import struct

from PIL import Image

from diagnostics.build_checked_upper import ACC_GAP, STUDIO_TARGET, image
from diagnostics.build_loadcheck import layout
from ..control import transact, wait_ready
from ..gem_control import Desktop
from .check_accessory_pc import send
from .check_reply_frame import batches
from .gem_cycle import hatari_command, sample
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def compare(args):
    raw_acc = (args.drive / "GEMCTL.ACC").read_bytes()
    raw_prg = (args.drive / "VSSTUDIO/VSTUDIO.PRG").read_bytes()
    acc, meta = image(raw_acc, True)
    prg, studio = image(raw_prg, False)
    original = args.case == "original"
    reject = args.case == "bad-crc"
    if reject:
        damaged = bytearray(prg)
        offset = 28 + studio["loader"] + 0x2dcc
        if damaged[offset:offset+2] != b"\x24\x45":
            raise RuntimeError("unknown embedded instruction")
        damaged[offset] ^= 0x40
        prg = bytes(damaged)
    launch, crash, hello = batches(args.trace)
    work = args.work
    fifo = work / "hatari.fifo"

    def prepare(root):
        (root / "GEMCTL.ACC").write_bytes(acc)
        if not original:
            (root / "VSSTUDIO/VSTUDIO.PRG").write_bytes(prg)

    def snapshot(name):
        path = work / name
        hatari_command(fifo, f"hatari-debug savebin {name} #0 #1048576")
        wait_for(lambda: path.exists() and path.stat().st_size == 1048576, 4, "incomplete RAM dump")
        return path.read_bytes()

    with boot(args, prepare) as (usb, net, codec):
        desks = Desktop(usb, codec), Desktop(net, codec)
        ram = snapshot("idle.bin")
        loader = ram.index(acc[28:28+meta["loader"]])
        code = raw_acc[28:28+meta["text_bytes"]]
        protected = loader + ACC_GAP
        if not 0x80000 <= protected < 0x100000 or ram[protected:protected+len(code)] != code:
            raise RuntimeError(f"no upper accessory at {protected:#x}")
        base = struct.unpack_from(">8I", ram, loader-256)
        bottom = loader + meta["body_bytes"] + meta["loader"]
        if base[0] != loader-256 or base[2] != loader or base[6] != bottom or (
                base[6] + base[7] != protected + meta["body_bytes"] + meta["bss_bytes"]
                or base[6] + base[7] > base[1]):
            raise RuntimeError(f"unexpected accessory reservation {base}")
        print("loader", hex(loader), "protected accessory", hex(protected),
              "reserved TPA", hex(base[0]), hex(base[1]), flush=True)

        # Only the emulator sees these writes, inside the verified unused
        # portion of the accessory's own reservation. The normal PRG is intact.
        before = (args.incident / "before.bin").read_bytes()
        after = (args.incident / "after.bin").read_bytes()
        sites = [i for i, (a, b) in enumerate(zip(before, after, strict=True)) if a != b]
        if sites != [0x18242, 0x18642, 0x29642] or any(
                not bottom <= i < protected-1 or (before[i] ^ after[i]) != 64 for i in sites):
            raise RuntimeError("the incident sites must be inside unused ACC storage")
        for name, data in (("intact.bin", before), ("changed.bin", after)):
            for i in sites:
                word = int.from_bytes(data[i:i+2], "big")
                hatari_command(fifo, f"hatari-debug memwrite w #{i} #{word}")
            saved = snapshot(name)
            if any(saved[i:i+2] != data[i:i+2] for i in sites):
                raise RuntimeError("failed to set reserved words in Hatari")
        if desks[1].send(["crash"])[1]["crash"]["present"]:
            raise RuntimeError("unexpected saved exception")
        with Image.open(args.reference) as ref, Image.open(args.studio_reference) as folder:
            label = ref.crop((135, 119, 383, 128))
            icon = folder.crop((355, 71, 422, 80))
        desks[1].send(["dclick 34 120"])
        screen, (x, y) = wait_for_picture(fifo, work, label)
        screen.save(work / "root.png")
        desks[0].send([f"dclick {x+306} {y-17}"])
        screen, _ = wait_for_picture(fifo, work, icon)
        screen.save(work / "folder.png")
        start = 0x26876 - 0x8800 + ACC_GAP
        entry = start if original else STUDIO_TARGET
        text, initialized, bss, relocs = layout(raw_prg)
        loaded = bytearray(raw_prg[28:28+text+initialized])
        for at in relocs:
            val, = struct.unpack_from(">I", loaded, at)
            struct.pack_into(">I", loaded, at, val+entry)
        (work / "capture.ini").write_text("savebin launch.bin #0 #1048576\ncpureg\n")
        hatari_command(fifo, f"hatari-debug b pc = #{entry} :once :trace :file capture.ini")
        if reject:
            # Capture after 15 Vsync returns, with the error message visible.
            wait_loop = prg.index(bytes.fromhex("3f3c00254e4e548f51cbfff6")) - 28
            (work / "error.ini").write_text(
                "savebin rejected.bin #0 #1048576\nscreenshot crc-screen.png\ncpureg\n")
            hatari_command(fifo, f"hatari-debug b pc = #{start + wait_loop + 6}"
                           " && d3 & $ffff = #235 :once :trace :file error.ini")
        polls = sample(usb, {"diag": 1})["studio"]["polls"]["opens"]
        send(desks[0], codec, launch[0], "dclick 173 54")
        shot = work / "launch.bin"
        if reject:
            path = work / "rejected.bin"
            wait_for(lambda: path.exists() and path.stat().st_size == 1048576,
                     15, "no CRC refusal trace")
            ram = path.read_bytes()
            loaded[0x2dcc] ^= 0x40
            if ram[entry:entry+len(loaded)] != loaded:
                raise RuntimeError("corruption in RAM differs from the supplied input")
            wait_for_picture(fifo, work, icon)
            with Image.open(work / "crc-screen.png") as screen:
                screen.verify()
            if shot.exists() or sample(usb, {"diag": 1})["studio"]["polls"]["opens"] != polls:
                raise RuntimeError("failed CRC still allowed execution")
            print("CRC refusal, no entry or Studio polling")
        else:
            wait_for(lambda: shot.exists() and shot.stat().st_size == 1048576, 18, "missing entry capture")
            ram = shot.read_bytes()
            if ram[entry:entry+len(loaded)] != loaded or any(ram[entry+len(loaded):entry+len(loaded)+bss]):
                raise RuntimeError("mismatch in relocated program or cleared BSS")
            print("Studio at", hex(entry), len(loaded), "relocated bytes and", bss, "zero bytes")
            if wait_ready(net)["page"] != "Tracks":
                raise RuntimeError("missing Studio")
            for port, op, page in ((usb, "A", "Arrange"), (net, "T", "Tracks")):
                if transact(port, op, (), 6)["page"] != page:
                    raise RuntimeError(f"no {page}")
            if transact(net, "K", [ord("q")], 6).get("prompt") == "exit":
                transact(usb, "K", [ord("y")], 6)
        if send(desks[1], codec, crash[0], "crash")["crash"]["present"]:
            raise RuntimeError("exception in the protected layout")
        got = send(desks[0], codec, hello[0], "hello")
        if got["version"]["rom"] != "d331af30" or got["version"]["inject"] != "rom":
            raise RuntimeError("incorrect version line")
        remote = work / "sd/hd/REMOTE"
        if (remote/"CMD.TXT").read_bytes() != hello[1]:
            raise ValueError("different final request")
        ack = (remote / "ACK.TXT").read_bytes()
        if ack != (args.normal / "hello.ack").read_bytes():
            raise RuntimeError(f"expected intact version and sequence at original pointer, got {ack!r}")
        final = snapshot("returned.bin")
        if any(final[i:i+2] != after[i:i+2] for i in sites) or final[protected:protected+len(code)] != code:
            raise RuntimeError("reserved words or protected code changed")
        print("three changed words retained. Original full ACK", len(ack), "bytes")
    print("PASS", args.case, "upper accessory, Studio, fresh status over both links")


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "drive", "bench", "disk", "hatari", "tos", "firmware", "seed",
                 "trace", "incident", "normal", "reference", "studio-reference"):
        ap.add_argument("--"+name, required=True, type=lambda x: Path(x).resolve())
    ap.add_argument("--case", required=True, choices=("original", "checked", "bad-crc"))
    compare(ap.parse_args())
