"""Send a real GEM movement during a series of altered Fopen reads in Hatari.

The first altered poll checks the empty queue. Submit a request only after
that poll has returned, then verify its actual read result, USB history,
recorded ACK, repeat of the same ID on the opposite transport and pointer
position. The host never opens a physical device.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import struct
import time

from ..gem_control import Desktop
from .check_accessory_pc import send
from .check_idle_guard import site
from .check_idle_pattern import ACC, INF
from .check_open_args import registers
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for

COUNT = 5


def arm(work, name, btst, op, pc, usp, case):
    """Limit all changes to the named caller and the second S test."""
    chain = ""
    for pos in reversed(range(COUNT)):
        key = f"{name}-{pos}"
        pre = f"savebin {key}.base $85dc #8\nsavebin {key}.args #{usp} #8\n"
        edit = "memwrite b $85dc $23\n"
        back = "memwrite b $85dc $03\n"
        if case == "mode":
            edit += f"memwrite b #{usp+7} $01\n"
            back_mode = f"memwrite b #{usp+7} $00\n"
        else:
            back_mode = ""
        (work/(key+"-end.ini")).write_text(
            f"cpureg\nsavebin {key}.bin $85dc #8\n"+back_mode+chain)
        (work/(key+"-test.ini")).write_text(
            f"savebin {key}.read $85dc #8\n"+back+
            f"savebin {key}.back $85dc #8\n"
            f"b pc = #{pc} :once :trace :file {key}-end.ini\n")
        (work/(key+".ini")).write_text(
            pre+edit+f"b pc = #{btst+4} :once :trace :file {key}-test.ini\n")
        chain = (f"b pc = #{btst} && a0 = $85dc && ($85de).l = #{pc}"
                 f" && a1 = #{op} :once :trace :file {key}.ini\n")
    hatari_command(work/"hatari.fifo", "hatari-debug "+chain.strip())


def check_trace(work, name, pc, protected, case):
    values = []
    expected = struct.pack(">HIH", 0x300, pc, 0)
    changed = struct.pack(">HIH", 0x2300, pc, 0)
    arguments = set()
    for i in range(COUNT):
        key = f"{name}-{i}"
        for suffix, match in (("base", expected), ("read", changed), ("back", expected)):
            require((work/f"{key}.{suffix}").read_bytes() == match, "wrong stacked status")
        arguments.add(struct.unpack(">HIH", (work/f"{key}.args").read_bytes()))
        values.append(registers(work/"hatari.log", key)["D0"])
    require(len(arguments) == 1, "Fopen arguments changed between samples")
    code, addr, mode = arguments.pop()
    require(code == 0x3d and 0x800 <= addr <= 0xfff00 and not mode, "unexpected open")
    empty, wrong, rejected = 0xffffffdf, 0xffffffdc, 0xffffffa6
    if case == "mode":
        require(values == [rejected]*COUNT, f"ambiguous open accepted {values}")
    elif protected:
        require(values[0] == empty and values.count(empty) == COUNT-1 and
                sum(0x4000 <= r < 0x8000 for r in values) == 1,
                f"expected one handle during the changed reads {values}")
    else:
        require(values == [wrong]*COUNT, f"unexpected control return {values}")
    return [v if v < 0x80000000 else v - 0x100000000 for v in values]


def request(d, name, case, desks, fd, codec, btst, op, pc, usp, dest, protected):
    sender, receiver = desks
    time.sleep(.6)
    start = sample(fd, {"diag": 1})
    arm(d, name, btst, op, pc, usp, case)
    wait_for(lambda: (d/(name+"-0.bin")).is_file(), 6, "initial altered poll not observed")
    cmd = "move %d %d" % dest
    token, ack = sender.send([cmd])
    require((ack["x"], ack["y"]) == dest, "wrong acknowledgement")
    wait_for(lambda: (d/f"{name}-{COUNT-1}.bin").is_file(), 6, "missing final altered poll")
    time.sleep(.9)
    d0 = check_trace(d, name, pc, protected, case)
    retry = send(receiver, codec, token, cmd)
    require(retry == ack, "repeat of same ID did not return same acknowledgement")
    time.sleep(.7)
    end = sample(fd, {"diag": 1})
    last, first = end["gem"], start["gem"]
    require(last["id"] == token and last["stored"] == first["stored"]+1 and not last["pending"]
            and last["errors"] == first["errors"] and
            last["polls"]["while_pending"] > first["polls"]["while_pending"],
            "lost request, duplicate store, missing pending read or write failure")
    cursor = start["drive_seq"]
    rows, frames = [], []
    with (d/(name+".jsonl")).open("x") as stream:
        while cursor < end["drive_seq"]:
            page = sample(fd, {"diag": 2, "after": cursor})
            stream.write(json.dumps(page)+"\n")
            require(page["after"] == cursor and not page["lost"] and page["calls"] and
                    page["through"] == cursor+len(page["calls"]) and not page["pterm_owners"]
                    and "tos" not in page, "bad page, process exit or TOS exception")
            frames.extend([[i+len(rows), *entry] for i, *entry in page.get("frames", [])])
            rows.extend(c for _, c in page["calls"])
            cursor = page["through"]
    details = dict(link=name, case=case, before=start, after=end, returned=d0, token=token,
                   calls=rows, frames=frames)
    (d/(name+".json")).write_text(json.dumps(details)+"\n")
    require(rows.count(0x456) == 1 and rows.count(0x43c) == 1 and rows[-2:] == [0x43d]*2,
            f"unexpected response publication or stopped polls {rows}")
    if protected:
        kind, word = (6, 0xffff) if case == "mode" else (5, 0x3d)
        require(len(frames) == rows.count(0x482) == COUNT, "missing argument observation")
        for index, *entry in frames:
            require(rows[index] == 0x482 and entry == [kind, pc, 0x300, word, usp],
                    "unexpected open record")
            if case == "read":
                require(rows[index+1] == 0x43d, "argument check did not lead to an open")
    else:
        require(not frames and rows.count(0x403) == rows.count(0x404) == COUNT,
                "missing control lookup")
    reply = receiver.send(["hello"])[1]
    require((reply["x"], reply["y"]) == dest, "other link saw stale position")
    print(f"PASS {name} {case}, returns {d0}, one store, one ACK publication, "
          f"repeat over opposite link, position {dest}", flush=True)


def run(args):
    raw = args.guest.read_bytes()
    build = args.firmware/"build"
    info = json.loads((build/"guest.json").read_text())
    protected = bool(info.get("open_args"))
    require(protected != args.control and info.get("idle_guard")
            and sha256(raw).hexdigest() == info["guest_sha256"]
            and sha256((build/"drives-emulator.mdfw").read_bytes()).hexdigest() == info["plugin_sha256"]
            and sha256(args.tos.read_bytes()).hexdigest() == TOS
            and sha256((args.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC
            and sha256((args.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF,
            "wrong build or reference desktop")
    btst = site(raw, "0810 0005 6606 4e68 5d88 6008")
    table = site(raw, "203b 0006 6000 0162", 8)-0xfa0000
    fopen = struct.unpack_from(">I", raw, table+4*0x3d)[0]
    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        usb, wifi = Desktop(fd, codec), Desktop(net, codec)
        hello = usb.send(["hello"])[1]
        require(hello["version"]["rom"] == "d331af30" and hello["rez"] == 1, "wrong desktop")
        previous = hello["x"], hello["y"]
        for case in (("read", "mode") if protected else ("read",)):
            for name, links, dest in (("usb", (usb, wifi), (400, 127)), ("wifi", (wifi, usb), (272, 92))):
                require(previous != dest, "pointer was already at destination")
                request(args.work, name+"-"+case, case, links, fd, codec,
                        btst, fopen, 0x8d1c0, 0x90a4c, dest, protected)
                previous = dest
        for desk in (wifi, usb):
            require(desk.send(["crash"])[1]["crash"] == {"present": False}, "saved exception")
        print("PASS no saved exception on either link")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "guest"):
        cli.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    cli.add_argument("--control", action="store_true")
    run(cli.parse_args())
