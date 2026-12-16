"""Isolate a single bad status read during Fopen argument selection in Hatari.

No CPU register, handler address or code is patched. The primary case
changes one byte for exactly one BTST after the opcode has been decoded.
Two refusal tests also make the open mode or opcode disagree. They must
return before the instruction fetching the filename.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import struct
import time

from ..gem_control import Desktop
from .check_idle_guard import site
from .check_idle_pattern import ACC, INF
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def registers(log, label):
    text = log.read_text(errors="replace")
    marker = f"> savebin {label}.bin "
    require(text.count(marker) == 1, "missing register capture "+label)
    block = text.split(marker)[0].rsplit("> cpureg\n", 1)[1]
    pairs = re.findall(r"\b([DA][0-7]|USP|ISP)\s+([A-Fa-f0-9]{8})\b", block)
    require(len(pairs) == 18 and len(dict(pairs)) == 18, "incomplete register block")
    return {name: int(value, 16) for name, value in pairs}


def collect(d, fd, cursor):
    stop = sample(fd, {"diag": 1})["drive_seq"]
    calls, events = [], []
    with (d/"history.jsonl").open("x") as out:
        while cursor < stop:
            page = sample(fd, {"diag": 2, "after": cursor})
            out.write(json.dumps(page)+"\n")
            require(page["after"] == cursor and page["calls"] and not page["lost"]
                    and page["through"] == cursor+len(page["calls"]) and "tos" not in page
                    and not page["pterm_owners"], "incomplete history or TOS fault")
            events.extend([[len(calls)+i, *frame] for i, *frame in page.get("frames", [])])
            calls.extend(cmd for _, cmd in page["calls"])
            cursor = page["through"]
    require(calls[-3:] == [0x43d]*3, "polling did not resume")
    return calls, events


def experiment(args):
    d = args.work
    image = args.guest.read_bytes()
    fw = args.firmware / "build"
    meta = json.loads((fw/"guest.json").read_text())
    require(sha256((fw/"drives-emulator.mdfw").read_bytes()).hexdigest() == meta["plugin_sha256"]
            and sha256(image).hexdigest() == meta["guest_sha256"], "unmatched firmware")
    require(sha256(args.tos.read_bytes()).hexdigest() == TOS
            and sha256((args.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC
            and sha256((args.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF,
            "wrong reference desktop")
    protected = args.profile == "args"
    require(bool(meta.get("open_args")) == protected
            and bool(meta.get("idle_guard")) == (args.profile != "signal"),
            "wrong comparison build")
    refusal = args.case in ("mode", "opcode")
    damaged = args.case != "clean"
    btst = site(image, "0810 0005 6606 4e68 5d88 6008")
    index = site(image, "203b 0006 6000 0162", 8) - 0xfa0000
    op = struct.unpack_from(">I", image, index+4*0x3d)[0]
    path = image.index(bytes.fromhex("2868 0008 3628 000c"), op-0xfa0000, op-0xfa0000+40)+0xfa0000
    caller = 0x849b8 if args.profile == "signal" else 0x8d1c0
    usp = 0x88244 if args.profile == "signal" else 0x90a4c
    changes = {0x85dc: 0x23} if damaged else {}
    if refusal:
        location, value = (usp+7, 1) if args.case == "mode" else (usp+1, 0x3e)
        changes[location] = value

    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        usb, wifi = Desktop(fd, codec), Desktop(net, codec)
        require(usb.send(["hello"])[1]["version"]["rom"] == "d331af30", "wrong ROM")
        time.sleep(1)
        cursor = sample(fd, {"diag": 1})["drive_seq"]
        cond = f" && a0 = $85dc && ($85de).l = #{caller} && a1 = #{op}"
        before = "".join("memwrite b $%x $%x\n" % (a, v) for a, v in changes.items())
        restore = "memwrite b $85dc $03\n" if damaged else ""
        steps = [("entry", btst, cond, before), ("read", btst+4, "", restore),
                 ("dispatch", op, "", "")]
        if not refusal:
            steps.append(("filename", path+4, "", ""))
        steps.extend([("result", caller, "", ""), ("next", btst, cond, "")])
        arm = ""
        for label, pc, condition, action in reversed(steps):
            body = f"cpureg\nsavebin {label}.bin #0 #1048576\n"
            if label == "dispatch" and refusal:
                # Exclude the following, unmodified poll from this check.
                body += "b pc = #%d && ($%x).b = $%02x :once :trace :file bad.ini\n" % (path, location, value)
                (d/"bad.ini").write_text("savebin bad.bin #0 #1048576\n")
            (d/(label+".ini")).write_text(body+action+arm)
            arm = f"b pc = #{pc}{condition} :trace :once :file {label}.ini\n"
        hatari_command(d/"hatari.fifo", "hatari-debug "+arm.strip())
        wait_for(lambda: (d/"next.bin").exists() and (d/"next.bin").stat().st_size == 1<<20,
                 8, "no following GEM poll")
        if refusal:
            evidence = (d/"hatari.log").read_text(errors="replace")
            # The echo of the command does not prove the debugger accepted
            # it. Require the parsed condition and confirmation of its file.
            condition = "pc = #%d && ( $%x ) . b = $%02x" % (path, location, value)
            require(condition in evidence and
                    "Execute debugger commands from 'bad.ini' file on hit." in evidence,
                    "refusal breakpoint not armed")
        snapshots = {k: (d/(k+".bin")).read_bytes() for k, *_ in steps}
        regs = {k: registers(d/"hatari.log", k) for k in snapshots}
        data = snapshots["entry"]
        require(all(len(b) == 1 << 20 for b in snapshots.values()), "short capture")
        require(struct.unpack_from(">HIH", data, 0x85dc) == (0x300, caller, 0)
                and not any(data[0x85e4:0x85e8]) and regs["entry"]["USP"] == usp
                and regs["entry"]["A1"] == op and regs["entry"]["A0"] == 0x85dc,
                "not the measured GEM frame")
        command, filename, mode = struct.unpack_from(">HIH", data, usp)
        require(command == 0x3d and not mode and data[filename:filename+18] == b"C:\\REMOTE\\CMD.TXT\0",
                "not a read of the GEM command queue")
        only = bytearray(data)
        for a, v in changes.items():
            require(only[a] != v, "intended change is absent")
            only[a] = v
        require(snapshots["read"] == only, "unexpected change at BTST")
        only[0x85dc] = 3
        require(snapshots["dispatch"] == only and regs["dispatch"]["A0"] == (
                0x85dc if damaged else usp-6), "wrong stack selected or edit not restored")
        require(not (d/"bad.bin").exists(), "filename read on ambiguous input")
        misread = damaged and not protected
        if not refusal:
            require(regs["filename"]["A4"] == (0 if misread else filename), "unexpected filename source")
        expect = -90 if refusal else -36 if misread else -33
        returned = regs["result"]
        require(returned["D0"] == (expect & 0xffffffff), "unexpected Fopen result")
        for name in ("D1", "D2", "D3", "D4", "D5", "D6", "D7", "A2", "A3", "A4", "A5", "USP"):
            require(returned[name] == regs["entry"][name], "changed caller register "+name)
        require(returned["A7"] == usp and returned["ISP"] == 0x85e2, "stack did not unwind")
        time.sleep(1.2)
        calls, events = collect(d, fd, cursor)
        if misread:
            require([x for x in calls if x != 0x43d] == [0x403, 0x404] and not events,
                    "missing original drive lookup")
        elif damaged:
            require([x for x in calls if x != 0x43d] == [0x482], "unexpected handler activity")
            kind, opword = (6, 0xffff) if refusal else (5, 0x3d)
            require(events == [[calls.index(0x482), kind, caller, 0x300, opword, usp]],
                    f"wrong Fopen record {events}")
        else:
            require(not events and set(calls) == {0x43d}, "unexpected clean activity")
        for link in (wifi, usb):
            require(link.send(["crash"])[1]["crash"] == {"present": False}, "TOS exception")
        wifi.send(["move 400 127"])
        reply = usb.send(["hello"])[1]
        require((reply["x"], reply["y"]) == (400, 127), "Wi-Fi move missing on USB")
        print("PASS", args.profile, args.case, "D0", expect, "calls", calls, "frames", events,
              "GEM answered on both links")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "guest"):
        cli.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    cli.add_argument("--profile", choices=("signal", "idle", "args"), required=True)
    cli.add_argument("--case", choices=("clean", "read", "mode", "opcode"), required=True)
    options = cli.parse_args()
    if options.case in ("mode", "opcode") and options.profile != "args":
        cli.error("refusal cases need the checked build")
    experiment(options)
