"""Replay status read changes on the two word loads in the Word 1 guest.

Restoration follows the MOVE.W before its register BTST. Check the data read
by the processor and the handler called, the actual pathname pointer, the
complete reply and both links. All changes are inside a private Hatari.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import struct
import time

from ..gem_control import Desktop
from .check_idle_guard import site
from .check_idle_pattern import ACC, INF
from .check_open_args import collect, registers
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for

SSP, USP, CALLER = 0x85dc, 0x90a4c, 0x8d1c0


def cases():
    # A changed trace bit on just the read cannot change the selected stack.
    for name, stage, mask in (("clean", 0, 0), ("first", 1, 0x2000), ("second", 2, 0x2000),
                              ("first14", 1, 0x4000), ("second14", 2, 0x4000),
                              ("first15", 1, 0x8000), ("second15", 2, 0x8000)):
        yield name, mask if stage == 1 else 0, mask if stage == 2 else 0


def check(work, fd, code, dispatch, args, fopen, pterm, filename, one, two):
    path = work/code
    path.mkdir()

    def edit(mask, restore=False):
        if not mask:
            return ""
        return f"memwrite w #{SSP} #{0x0300 if restore else 0x0300 ^ mask}\n"

    steps = [("entry", dispatch, " && a7 = $85dc && ($85de).l = $8d1c0", edit(one)),
             ("op", dispatch+2, "", edit(one, True)),
             ("select", args, "", edit(two)),
             ("args", args+2, "", edit(two, True))]
    if one == 0x2000:
        steps.append(("misroute", pterm, "", ""))
    steps += [("open", fopen, "", ""), ("path", filename+4, "", ""), ("reply", CALLER, "", "")]
    cmd = ""
    for name, pc, cond, change in reversed(steps):
        # Hatari resolves nested paths from the current script's directory.
        script = f"{code}-{name}.ini"
        (work/script).write_text(f"cpureg\nsavebin {code}/{name}.bin #0 #1048576\n{change}{cmd}")
        cmd = f"b pc = #{pc}{cond} :trace :once :file {script}\n"
    cursor = sample(fd, {"diag": 1})["drive_seq"]
    hatari_command(work/"hatari.fifo", "hatari-debug "+cmd.strip())
    response = path/"reply.bin"
    wait_for(lambda: response.exists() and response.stat().st_size == 1 << 20, 8,
             f"missing Fopen return in {code}")
    time.sleep(1)
    calls, records = collect(path, fd, cursor)
    mem = {s: (path/(s+".bin")).read_bytes() for s, *_ in steps}
    regs = {s: registers(work/"hatari.log", f"{code}/{s}") for s in mem}
    require(all(len(b) == 1 << 20 for b in mem.values()), "incomplete capture")
    for before, after, mask in (("entry", "op", one), ("select", "args", two)):
        data = mem[before]
        require(struct.unpack_from(">HIH", data, SSP) == (0x0300, CALLER, 0)
                and regs[before]["USP"] == USP, "wrong status or caller")
        altered = bytearray(data)
        altered[SSP] ^= mask >> 8
        require(mem[after] == altered and regs[after]["D0"] & 0xffff == 0x0300 ^ mask,
                "the intended word was not the only change or it was not read")
    opcode, ptr, mode = struct.unpack_from(">HIH", mem["entry"], USP)
    require(opcode == 0x3d and mode == 0
            and mem["entry"][ptr:ptr+18] == b"C:\\REMOTE\\CMD.TXT\0", "unexpected Fopen")
    handler = pterm if one == 0x2000 else fopen
    via = regs["misroute" if handler == pterm else "open"]
    require(regs["select"]["A1"] == handler and regs["select"]["A0"] == SSP
            and via["D0"] == handler and via["A1"] == handler
            and via["A0"] == (SSP if two == 0x2000 else USP-6),
            "D0, handler or argument stack differs")
    require(regs["open"]["D0"] == fopen and regs["path"]["A0"] == USP-6
            and regs["path"]["A4"] == ptr and regs["reply"]["D0"] == 0xffffffdf,
            "wrong handler, pathname or GEMDOS result")
    require(all(mem[k][SSP:SSP+8] == mem["entry"][SSP:SSP+8]
                for k in ("open", "path", "reply")), "saved status changed")
    kind = 2 if one == 0x2000 else 5 if two == 0x2000 else 0
    if kind:
        require(calls.count(0x482) == 1, "missing or duplicate report")
        index = calls.index(0x482)
        require(calls[index+1] == 0x43d and records == [[index, kind, CALLER, 0x0300, 0x3d, USP]],
                "expected a single correction immediately followed by Fopen")
    require(set(calls) == ({0x482, 0x43d} if kind else {0x43d})
            and len(records) == int(bool(kind)), "unexpected drive activity")
    print("PASS", code, "correct argument address and filename, result -33, event", kind, flush=True)


def run(opts):
    build = opts.firmware/"build"
    meta = json.loads((build/"guest.json").read_text())
    raw = opts.guest.read_bytes()
    require(meta.get("word_status") and meta.get("open_args")
            and sha256(raw).hexdigest() == meta["guest_sha256"]
            and sha256((build/"drives-emulator.mdfw").read_bytes()).hexdigest() == meta["plugin_sha256"]
            and sha256(opts.tos.read_bytes()).hexdigest() == TOS
            and sha256((opts.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC
            and sha256((opts.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF,
            "unmatched firmware or reference desktop")
    entry = site(raw, "3017 0800 000d 6622 4e68 3010")
    select = site(raw, "3010 0800 000d 6606 4e68 5d88 6008")
    table = site(raw, "203b 0006 6000 0162", 8)-0xfa0000
    fopen = struct.unpack_from(">I", raw, table+4*0x3d)[0]
    pterm = struct.unpack_from(">I", raw, table)[0]
    filename = raw.index(bytes.fromhex("2868 0008 3628 000c"),
                         fopen-0xfa0000, fopen-0xfa0000+40)+0xfa0000
    with boot(opts, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        wire, radio = Desktop(fd, codec), Desktop(net, codec)
        require(wire.send(["hello"])[1]["version"]["rom"] == "d331af30", "wrong TOS")
        time.sleep(1)
        for name, one, two in cases():
            check(opts.work, fd, name, entry, select, fopen, pterm, filename, one, two)
        for link in (radio, wire):
            require(link.send(["crash"])[1]["crash"] == {"present": False}, "unexpected exception")
        radio.send(["move 400 127"])
        reply = wire.send(["hello"])[1]
        require((reply["x"], reply["y"]) == (400, 127), "USB did not see Wi-Fi move")
        print("PASS Wi-Fi move confirmed over USB, no saved exception")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("hatari", "firmware", "work", "guest", "bench", "tos", "disk", "drive", "seed"):
        cli.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    run(cli.parse_args())
