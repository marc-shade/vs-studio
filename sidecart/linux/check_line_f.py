"""Compare conditional bit-14 changes in GEM's Line-F dispatcher to saved ST reports.

This test runs only on private Signal 6 guests. A positive reproduction requires
all 108 bytes in both the actual exception record and the Pico history. A clean
comparison must execute the same instruction, continue opening the command
file and reply on both links. Never take a command or address from a log.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from ..tos_records import decode
from .check_idle_guard import site
from .check_idle_pattern import ACC, INF
from .check_idle_return import observed
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample
from .private_guest import boot

SIGNAL = "e2651ba85a68e285317baa17512d454380efa12aa9477006d02c5f91285f7a42"
EPILOGUE = "pc = $a77e && a7 = $84ca && d1 & $ffff = $2000 && ($84d6).l = $fe44a2"
ENTRY = "pc = $a756 && a7 = $85c2 && a4 = 1 && ($85c4).l = $fe5f60"
# Record, instruction address, unmodified instruction, illegal/address error PC.
CASES = {36: (0xa790, 0x4e5e, EPILOGUE, 0xa790),
         40: (0xa760, 0x6614, ENTRY, 0xa762),
         44: (0xa788, 0x588f, EPILOGUE, 0xa788)}


def changed(data, address):
    return data[:address] + bytes([data[address] ^ 0x40]) + data[address+1:]


def arm(opts, condition, location, opcode, pterm):
    edit = restore = ""
    if opts.bit14:
        edit = f"memwrite w #{location} #{opcode ^ 0x4000}\nsavebin set.bin #0 #1048576\n"
        restore = f"memwrite w #{location} #{opcode}\nsavebin back.bin #0 #1048576\n"
    stages = [("before", condition, edit), ("fetch", f"pc = #{location}", "")]
    if opts.bit14:
        stages.extend([("vector", "pc & $ffffff = $fc0a1a", restore),
                       ("term", f"pc = #{pterm}", "")])
    cmd = ""
    for label, where, code in reversed(stages):
        (opts.work/(label+".ini")).write_text(f"cpureg\nsavebin {label}.bin #0 #1048576\n{code}{cmd}")
        cmd = f"b {where} :trace :once :file {label}.ini\n"
    hatari_command(opts.work/"hatari.fifo", "hatari-debug "+cmd.strip())


def capture(opts, fd, cursor):
    calls = []
    limit = time.monotonic()+18
    after_fetch = None
    with (opts.work/"pages.jsonl").open("x") as out:
        while time.monotonic() < limit:
            page = sample(fd, {"diag": 2, "after": cursor})
            out.write(json.dumps(page)+"\n")
            require(page["after"] == cursor and not page["lost"]
                    and page["through"] == cursor+len(page["calls"]), "noncontiguous history")
            cursor = page["through"]
            if "tos" in page:
                require(opts.bit14 and page["pterm_owners"] == [[0, 0xa656]], "unexpected fault")
                return decode(page)[1]
            require(not page["pterm_owners"] and all(c == 0x43d for _, c in page["calls"]),
                    "unexpected work before exit")
            calls.extend(page["calls"])
            if not opts.bit14 and (opts.work/"fetch.bin").exists():
                if after_fetch is None:
                    after_fetch = len(calls)
                if len(calls) >= after_fetch+5:
                    return None
            time.sleep(.075)
    raise TimeoutError("did not observe the selected GEM instruction and expected outcome")


def run(opts):
    location, opcode, condition, pc = CASES[opts.record]
    physical = observed(opts.incident, opts.record)
    frame = 84 if opts.record == 40 else 76
    require(physical[68] == (3 if opts.record == 40 else 4)
            and int.from_bytes(physical[frame+2:frame+6], "big") == pc,
            "incident number does not match the expected exception")
    raw = opts.guest.read_bytes()
    build = opts.firmware/"build"
    meta = json.loads((build/"guest.json").read_text())
    require(sha256(raw).hexdigest() == SIGNAL == meta["guest_sha256"]
            and sha256((build/"drives-emulator.mdfw").read_bytes()).hexdigest() == meta["plugin_sha256"]
            and sha256(opts.tos.read_bytes()).hexdigest() == TOS
            and sha256((opts.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC
            and sha256((opts.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF,
            "unexpected Signal 6, TOS or accessory")
    table = site(raw, "203b 0006 6000 0162", 8)-0xfa0000
    pterm = int.from_bytes(raw[table:table+4], "big")

    def memory(name):
        data = (opts.work/(name+".bin")).read_bytes()
        require(len(data) == 1048576, "incomplete "+name)
        return data

    with boot(opts, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        # No GEM requests here. "hello" changes the accessory's working
        # registers and no longer matches the hands-off boot on the bench.
        time.sleep(.9)
        seq = sample(fd, {"diag": 1})["drive_seq"]
        arm(opts, condition, location, opcode, pterm)
        record = capture(opts, fd, seq)
        initial, fetched = memory("before"), memory("fetch")
        require(initial[0x2c:0x30] == bytes.fromhex("0000a756")
                and not any(initial[0x380:0x384])
                and initial[location:location+2] == opcode.to_bytes(2, "big"),
                "unexpected dispatcher, instruction or initial fault")
        if opts.bit14:
            edited, vector, back = memory("set"), memory("vector"), memory("back")
            require(edited == changed(initial, location) and back == changed(vector, location)
                    and fetched[location:location+2] == edited[location:location+2]
                    and vector[location:location+2] == edited[location:location+2]
                    and back[location:location+2] == initial[location:location+2],
                    "incorrect change or restoration")
            require(record == memory("term")[0x380:0x3ec], "different TOS and Pico records")
            delta = [i for i, (expected, actual) in enumerate(zip(physical, record, strict=True)) if expected != actual]
            require(not delta, f"physical record differs at offsets {delta}")
            print(f"REPRODUCED {opts.record} at {location:06x} {opcode:04x} -> "
                  f"{opcode ^ 0x4000:04x}, all 108 bytes in both guest and Pico history")
        else:
            require(fetched[location:location+2] == initial[location:location+2],
                    "instruction changed during control")
            for link in (net, fd):
                require(Desktop(link, codec).send(["crash"])[1]["crash"] == {"present": False},
                        "exception after clean comparison")
            print(f"PASS {location:06x} unchanged, five subsequent polls, both links, no exception")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for field in ("hatari", "firmware", "work", "guest", "bench", "tos", "disk", "drive", "seed", "incident"):
        cli.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    cli.add_argument("--record", type=int, choices=CASES, required=True)
    mode = cli.add_mutually_exclusive_group(required=True)
    mode.add_argument("--bit14", action="store_true")
    mode.add_argument("--clean", action="store_true")
    run(cli.parse_args())
