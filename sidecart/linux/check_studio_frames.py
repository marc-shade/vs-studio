"""Check Studio pages, real process exit and return to GEM in a private Hatari guest."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import time

from PIL import Image

from ..control import DESKS, PAGES, transact
from ..gem_control import Desktop
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import launch_studio
from .private_guest import boot
from .test_supervision import wait_for


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"
    rom = args.guest.read_bytes()
    info = json.loads((args.firmware / "build/guest.json").read_text())
    if not info.get("trap_check") or info["guest_sha256"] != hashlib.sha256(rom).hexdigest():
        raise ValueError("wrong plugin or ROM")
    prefix = bytes.fromhex("d040 d040 203b 0006 6000")
    if rom.count(prefix) != 1:
        raise ValueError("GEMDOS table not identified")
    terminate = struct.unpack_from(">I", rom, rom.index(prefix)+12)[0]

    with boot(args, lambda root: root.is_dir()) as (master, net, codec):
        usb, wlan = Desktop(master, codec), Desktop(net, codec)
        with Image.open(args.reference) as image:
            label = image.crop((135, 119, 383, 128))
        launch_studio(wlan, usb, net, fifo, work, label, args.studio_reference)
        rows = []

        def click(x, y, page, desk=None):
            port = (master, net)[len(rows) % 2]
            other = net if port == master else master
            ack = transact(port, "C", (x, y), 8)
            echo = transact(other, "S", (), 8)
            if ack["result"] != "ok" or ack["prompt"] != "none" or echo["result"] != "ok":
                raise ValueError(f"non-idle response {ack}, {echo}")
            for reply in (ack, echo):
                if reply["page"] != page or (desk is not None and reply["desk"] != desk):
                    raise ValueError(f"expected {page} {desk}, got {reply}")
            time.sleep(.25)
            screen = video_frame(fifo, work, full_color=True)
            slug = page if desk is None else DESKS[desk]
            name = f"{len(rows):02d}-{slug}.png"
            screen.save(work/name)
            print(slug, ack["id"], echo["id"], flush=True)
            rows.append(dict(sent="usb" if port == master else "wifi", click=[x,y], slug=slug,
                             acknowledged=ack, read_back=echo, image=name,
                             rgb=hashlib.sha256(screen.tobytes()).hexdigest()))

        for n, x in enumerate((112, 200, 288, 375, 460, 550)):
            click(x, 5, PAGES[n])
        click(375, 5, "Session")
        click(410, 82, "Joystick")
        click(112, 5, "Tracks")
        for n in range(len(DESKS)):
            click(50+n*106, 181, "Tracks", n)
        click(50, 181, "Tracks", 0)
        (work/"pages.json").write_text(json.dumps(rows, indent=2)+"\n")
        for choices in (PAGES, DESKS):
            states = {x["slug"]: x["rgb"] for x in rows if x["slug"] in choices}
            if len(set(states.values())) != len(choices):
                raise ValueError(f"missing or repeated frame in {states}")

        (work/"exit.ini").write_text("cpureg\nsavebin exit.bin #0 #1048576\n")
        hatari_command(fifo, f"hatari-debug b pc = #{terminate} :once :trace :file exit.ini")
        at_exit = sample(master, {"diag": 1})
        launched_polls = at_exit["gem"]["polls"]["opens"]
        start = at_exit["drive_seq"]
        closing = transact(master, "K", [ord("q")], 8)
        if closing.get("prompt") == "exit":
            closing = transact(net, "K", [ord("y")], 8)
        if closing["result"] != "ok":
            raise RuntimeError(f"exit failed {closing}")
        path = work/"exit.bin"
        wait_for(lambda: path.exists() and path.stat().st_size == 1 << 20, 10, "no termination")
        ram = path.read_bytes()
        owner = struct.unpack_from(">I", ram, 0x602c)[0]
        wait_for(lambda: sample(master, {"diag": 1})["gem"]["polls"]["opens"] > launched_polls,
                 10, "GEM did not resume")
        end = sample(master, {"diag": 1})["drive_seq"]
        pages = []
        while start < end:
            page = sample(master, {"diag": 2, "after": start})
            if page["lost"] or not page["calls"] or page.get("tos"):
                raise RuntimeError(f"trace interrupted: {page}")
            pages.append(page)
            start = page["through"]
        (work/"termination.json").write_text(json.dumps(pages, indent=2)+"\n")
        tagged = [(p, f) for p in pages for f in p.get("frames", [])]
        exits = [(p, ix, addr) for p in pages for ix, addr in p["pterm_owners"]]
        if len(tagged) != 1 or len(exits) != 1:
            raise ValueError(f"expected one tagged exit, observed {len(tagged)}, {len(exits)}")
        page, (position, kind, pc, sr, op, arg) = tagged[0]
        if (exits[0] != (page, position, owner) or not owner or kind != 1
                or page["calls"][position][1] != 0x44c or op not in (0, 0x4c)
                or ram[pc-2:pc] != bytes.fromhex("4e41")
                or ram[arg:arg+2] != struct.pack(">H", op)
                or ram[0x380:0x384] != bytes(4)):
            raise ValueError(f"wrong exit frame {tagged}")
        if wlan.send(["crash"])[1]["crash"]["present"] or not usb.send(["hello"])[1]["version"]:
            raise RuntimeError("unhealthy GEM after exit")
        print(f"PASS {len(PAGES)} pages and {len(DESKS)} mixer tabs, verified normal GEMDOS "
              f"exit {op:#x}, owner {owner:#x}, PC {pc:#x}, SR {sr:#x} and clean GEM")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("hatari", "disk", "drive", "seed", "bench", "firmware", "reference",
                  "studio-reference", "work", "tos", "guest"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    run(parser.parse_args())
