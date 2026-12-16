"""Compare TOS 1.00 window frames with the same drive and mixed-link gestures.

All writes below are debugger edits to private Hatari guests only. No link
to a physical cartridge is accepted. Use a clean stock run as reference.
"""
import argparse
import hashlib
import json
from pathlib import Path
import time

from PIL import Image

from ..gem_control import Desktop
from .check_accessory_pc import send
from .gem_cycle import hatari_command, video_frame
from .private_guest import boot
from .test_supervision import wait_for

TOS = "5003ba9cb0ff1af57163a1a2fbe78e61fa6a8781d9721917778eb1b608828b80"
HEADER = (66, 17, 600, 37)
WORK = (66, 38, 598, 156)
DESK = "0000000b028000bd"
TRACE = [
    ("wifi", "hello"), ("wifi", "crash"), ("wifi", "move 400 127"), ("wifi", "hello"),
    ("usb", "hello"), ("usb", "move 319 99"), ("wifi", "hello"), ("usb", "dclick 34 120"),
    ("usb", "shot"), ("usb", "hello"), ("wifi", "hello"), ("wifi", "click 392 54 l"),
    ("usb", "click 176 54 l"), ("usb", "click 230 120 l"), ("usb", "crash"),
    ("wifi", "click 76 21 l"), ("wifi", "dclick 34 120"), ("usb", "shot"),
    ("usb", "dclick 392 54"), ("usb", "shot"), ("usb", "crash")
]


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def recorded(path, codec):
    seen = {}
    with path.open() as rows:
        for line in rows:
            r = json.loads(line)
            msg = r.get("message", {})
            if r["event"] in ("wifi_tx", "usb_tx") and "cmd" in msg and "gem" in msg:
                record = r["event"][:-3], bytes.fromhex(msg["cmd"])
                require(seen.setdefault(msg["gem"], record) == record, "ambiguous input batch")
    for (token, (link, data)), (name, command) in zip(seen.items(), TRACE, strict=True):
        require(link == name and
                data == codec.make_batch(token[:8], int(token[8:], 16), [command]),
                f"unexpected action in trace at {command}")
        yield token, link, command


def pixels(image, box):
    return image.convert("RGB").crop(box).tobytes()


def run(args):
    require(hashlib.sha256(args.tos.read_bytes()).hexdigest() == TOS, "wrong TOS")
    work = args.work
    fifo = work / "hatari.fifo"
    stock = args.case.startswith("stock")
    forced = args.case in ("freeze", "stock-freeze", "unknown", "clip")
    change = 0x4000 if args.case == "unknown" else int(forced)
    require(args.case == "stock" or args.reference, "supply an independent stock reference")
    with Image.open(args.root_reference) as source:
        require(source.size == (640, 200), "use the native ST Medium root screenshot")
        root_ref = source.convert("RGB")

    def complete_root(picture):
        # The diagnostic ACC has a different file size. Compare all icons,
        # the title and the status string after the five byte-count digits.
        regions = (WORK, (66, 17, 600, 27), (116, 27, 600, 37))
        return all(pixels(picture, box) == pixels(root_ref, box) for box in regions)

    def snapshot(name):
        p = work/(name+".bin")
        hatari_command(fifo, f"hatari-debug savebin {p.name} #0 #1048576")
        wait_for(lambda: p.exists() and p.stat().st_size == 1048576, 4, "missing RAM image")
        ram = p.read_bytes()
        screen = video_frame(fifo, work)
        screen.save(work/(name+".png"))
        return ram, screen

    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (usb, wifi, codec), \
            (work/"events.jsonl").open("x", buffering=1) as events:
        desks = {"usb": Desktop(usb, codec), "wifi": Desktop(wifi, codec)}

        def note(event, **kw):
            events.write(json.dumps(dict(event=event, **kw))+"\n")

        def inspect(name, freeze, desk=DESK):
            ack = desks[name].send(["frame"])[1]
            note("frame", link=name, ack=ack)
            require(ack["version"] == dict(version="1", rom="d331af30", freeze=f"{freeze:04x}",
                                           top="0001", desk=desk), f"unexpected frame {ack}")

        def refuse(actions, reason):
            try:
                desks["usb"].send(actions)
            except RuntimeError as exc:
                require(reason in str(exc), f"wrong refusal {exc}")
                note("refusal", commands=actions, reason=str(exc))
            else:
                raise ValueError(f"accepted {actions} instead of refusing {reason}")

        time.sleep(1)
        for step, (token, name, cmd) in enumerate(recorded(args.incident, codec)):
            if step == 18:
                before, root = snapshot("root")
                require(complete_root(root), "root display changed during capture")
                require(before[0xa0be:0xa0c0] == bytes(2), "unexpected freeze before folder")
                if not stock:
                    inspect("wifi", 0)
                    refuse(["repaint"], "state")
                    refuse(["frame", "repaint"], "alone")
                if change:
                    hatari_command(fifo, f"hatari-debug memwrite w $a0be #{change}")
                    if args.case == "clip":
                        hatari_command(fifo, "hatari-debug memwrite w $7042 #1")
            ack = send(desks[name], codec, token, cmd)
            note("action", step=step, link=name, cmd=cmd, ack=ack)
            if cmd == "crash":
                require(ack["crash"] == {"present": False}, "TOS saved an exception")
            if cmd.startswith(("click", "dclick")):
                time.sleep(.7)
            if step in (7, 16):
                # A click acknowledgement can precede even the first icon.
                # Do not accept or use a partly drawn root as the baseline.
                wait_for(lambda: complete_root(video_frame(fifo, work)), 12, "root never completed")
        ram, screen = snapshot("folder")
        require(ram[0xa0be:0xa0c0] == change.to_bytes(2, "big"), "unexpected freeze after folder")
        require(ram[0x7370:0x7372] == b"\0\1", "expected window 1")
        require(b" C:\\VSSTUDIO\\ " in ram and b"86178 bytes used in 3 items." in ram,
                "missing updated path or item count")
        require(pixels(screen, WORK) != pixels(root, WORK), "folder contents did not change")
        require((pixels(screen, HEADER) == pixels(root, HEADER)) == forced, "wrong heading transition")
        if args.case != "stock":
            with Image.open(args.reference/"folder.png") as ref:
                good = ref.convert("RGB")
            require(pixels(screen, WORK) == pixels(good, WORK), "folder work area differs from stock")
            if not forced:
                require(pixels(screen, HEADER) == pixels(good, HEADER), "folder title differs")
        if not stock:
            inspect("usb", change, "0001"+DESK[4:] if args.case == "clip" else DESK)
            if args.case == "freeze":
                ack = desks["wifi"].send(["repaint"])[1]
                note("repaint", ack=ack)
                require(ack["version"]["freeze"] == "0000", "repaint did not clear freeze")
                time.sleep(1)
                final, fixed = snapshot("fixed")
                inspect("usb", 0)
                require(final[0xa0be:0xa0c0] == bytes(2), "freeze remains")
                for box in (HEADER, WORK):
                    require(pixels(fixed, box) == pixels(good, box), f"repaint differs in {box}")
            refuse(["repaint"], "state")
            require(desks["wifi"].send(["crash"])[1]["crash"] == {"present": False},
                    "fault after repaint test")
        note("pass", case=args.case)
        print(f"PASS {args.case}, {len(TRACE)} mixed-link commands, RAM, title, item count and icons")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "incident"):
        parser.add_argument("--"+name, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--case", choices=("stock", "stock-freeze", "clean", "freeze", "unknown",
                                           "clip"), required=True)
    parser.add_argument("--reference", type=lambda s: Path(s).resolve())
    parser.add_argument("--root-reference", type=lambda s: Path(s).resolve(), required=True)
    run(parser.parse_args())
