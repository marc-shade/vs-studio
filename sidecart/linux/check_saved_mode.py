"""Reproduce an OS restart (or continued polling) after a stored mode change.

This is a fault reproducer in a disposable Hatari guest. A successful
'stored' run requires the TOS restart and the subsequent return of GEM.
Exactly one byte changes before GEMDRIVE reads the exception frame. The
comparison restores that byte on entry to the standard TOS trap handler.
"""
import argparse
import json
import struct
import time
from hashlib import sha256
from pathlib import Path

from ..gem_control import Desktop
from .check_idle_guard import site
from .check_idle_pattern import ACC, INF
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample, video_frame
from .private_guest import boot


def start_capture(opts, meta, raw):
    work = opts.work
    table = site(raw, "203b 0006 6000 0162", 8)-0xfa0000
    pterm = struct.unpack_from(">I", raw, table)[0]
    trap = site(raw, "0817 0005 6622 4e68 3010" if meta.get("trap_check") else "0817 0005 6606 4e68 3010")
    args_test = site(raw, "0810 0005 6606 4e68 5d88 6008")
    caller = 0x8d1c0 if meta.get("bank_screen") or meta.get("idle_guard") else 0x849b8
    poll = f"pc = #{trap} && a7 = $85dc && ($85de).l = #{caller}"
    restore = not opts.stored
    stages = [
        ("first", poll, "memwrite b $85dc $23\nsavebin changed.bin #0 #1048576\n"),
        ("second", f"pc = #{args_test}", ""),
        ("exit", f"pc = #{pterm}", ""),
        ("tos", "pc = $fc4cee && a7 = $85dc",
         "memwrite b $85dc $03\nsavebin restored.bin #0 #1048576\n" if restore else ""),
        ("path", "pc = $fc4cf4" if restore else "pc = $fc4d00", ""),
    ]
    if opts.stored:
        stages.extend([("boot_return", "pc = $fc0460", ""),
                       ("rom_jump", "pc = $fc0464", ""),
                       ("rom_start", "pc = $fc0020", "")])
    stages.append(("another", poll, ""))
    arm = ""
    for name, cond, change in reversed(stages):
        (work/(name+".ini")).write_text(f"cpureg\nsavebin {name}.bin #0 #1048576\n"+change+arm)
        arm = f"b {cond} :once :trace :file {name}.ini\n"
    hatari_command(work/"hatari.fifo", "hatari-debug "+arm.strip())
    return caller, [name for name, *_ in stages]


def capture(opts, fd, cursor):
    work = opts.work
    calls, owners, markers = [], [], []
    start = time.monotonic()
    ended = None
    shot = start
    with (work/"pages.jsonl").open("x") as out:
        while time.monotonic() - start < 65:
            page = sample(fd, {"diag": 2, "after": cursor})
            out.write(json.dumps(page)+"\n")
            out.flush()
            require(page["after"] == cursor and not page["lost"] and "tos" not in page
                    and page["through"] == cursor+len(page["calls"]), "lost history or a TOS fault")
            owners.extend([[len(calls)+i, base] for i, base in page["pterm_owners"]])
            markers.extend([[len(calls)+i, *r] for i, *r in page.get("frames", [])])
            calls.extend(page["calls"])
            cursor = page["through"]
            if time.monotonic() >= shot:
                video_frame(work/"hatari.fifo", work, full_color=True).save(
                    work/f"screen-{round(time.monotonic()-start, 2)}.png")
                shot = time.monotonic() + 1.25
            if (work/"another.bin").exists() and ended is None:
                ended = time.monotonic()
            if ended and time.monotonic()-ended >= 1.6:
                break
            if not page["calls"]:
                time.sleep(.10)
    require(ended is not None, "guest did not return to the same poll")
    return calls, owners, markers


def run(opts):
    work = opts.work
    raw = opts.guest.read_bytes()
    build = opts.firmware/"build"
    meta = json.loads((build/"guest.json").read_text())
    require(sha256(raw).hexdigest() == meta["guest_sha256"]
            and sha256((build/"drives-emulator.mdfw").read_bytes()).hexdigest() == meta["plugin_sha256"]
            and sha256(opts.tos.read_bytes()).hexdigest() == TOS
            and sha256((opts.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC
            and sha256((opts.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF,
            "unmatched firmware or reference desktop")

    with boot(opts, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        radio, wire = Desktop(net, codec), Desktop(fd, codec)
        require(wire.send(["hello"])[1]["version"]["rom"] == "d331af30", "wrong TOS")
        time.sleep(1)
        prior = sample(fd, {"diag": 1})
        caller, names = start_capture(opts, meta, raw)
        calls, owners, markers = capture(opts, fd, prior["drive_seq"])
        print("calls", [hex(c) for _, c in calls], "owners", owners, "frames", markers, flush=True)
        states = {k: (work/(k+".bin")).read_bytes() for k in names}
        require(all(len(b) == 1048576 for b in states.values()), "incomplete RAM capture")
        initial = states["first"]
        correct = struct.pack(">HIH", 0x300, caller, 0)
        forced = struct.pack(">HIH", 0x2300, caller, 0)
        changed = initial[:0x85dc]+b"\x23"+initial[0x85dd:]
        require(initial[0x85dc:0x85e4] == correct and (work/"changed.bin").read_bytes() == changed
                and initial[caller-2:caller+4].hex() == "4e41508f4e75", "wrong Fopen target or edit")
        for name in ("second", "exit", "tos"):
            require(states[name][0x85dc:0x85e4] == forced, "wrong SR at "+name)
        if not opts.stored:
            tos = states["tos"]
            require((work/"restored.bin").read_bytes() == tos[:0x85dc]+b"\x03"+tos[0x85dd:],
                    "incorrect TOS comparison edit")
        require(states["path"][0x85dc:0x85e4] == (forced if opts.stored else correct),
                "wrong selected TOS stack")
        require(states["another"][0x85dc:0x85e4] == correct, "next Fopen did not match")
        ops = [c for _, c in calls]
        require(ops.count(0x44c) == 1, "expected exactly one exit report")
        pos = ops.index(0x44c)
        owner = int.from_bytes(initial[0x602c:0x6030], "big")
        require(owner and owners == [[pos, owner]], "exit not attributed to the GEM owner")
        if meta.get("trap_check"):
            require(markers == [[pos, 1, caller, 0x2300, 0, 0x85e2]], "unexpected Pterm0 frame")
        else:
            require(not markers, "unexpected marker on baseline")
        require(ops[-4:] == [0x43d]*4, "missing resumed Fopen calls")
        if opts.stored:
            require(ops[pos+1] == 0x400 and ops.count(0x400) == 1, "no single Drives startup")
            print("REPRODUCED GEM exit, ROM restart, Drives startup",
                  (calls[pos+1][0]-calls[pos][0]) & 0xffffffff, "ms after exit")
        else:
            require(set(ops) == {0x43d, 0x44c} and ops[pos+1] == 0x43d, "unexpected interruption")
            print("REPRODUCED one false exit, then regular polling")
        for desk in (radio, wire):
            require(desk.send(["crash"])[1]["crash"] == {"present": False}, "saved TOS exception")
        print("PASS both links answered, no saved exception")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "guest"):
        cli.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    group = cli.add_mutually_exclusive_group(required=True)
    group.add_argument("--stored", action="store_true")
    group.add_argument("--clear-at-tos", action="store_true")
    run(cli.parse_args())
