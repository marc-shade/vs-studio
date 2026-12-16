"""Replay the order of reported exits as single status-read changes on real GEM opens.

This is an experiment in sufficiency. It deliberately assumes every reported
exit in a selected idle window should have been an open. The hardware log
does not prove this. It supplies only the positions, never debugger commands,
addresses, timing or input. The two firmware builds run private Hatari guests.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import struct
import time

from ..gem_control import Desktop
from .check_idle_guard import site
from .check_redraw import TOS, require
from .gem_cycle import hatari_command, sample
from .private_guest import boot

OPEN = 0x43d
EXIT = 0x44c
REPORT = 0x482
OWNER = 0xa656
ACC = "db3f5ab1c3b2b96c8184e4a0d31c806f863989ac58172025876f4475432ae2c4"
INF = "3d79b4cebcf923d26106e261ed7d7d1a49ecc1768e36855ee78c07897ba76892"


def plan(path, first, count):
    """Require a contiguous sequence with exactly one known owner and no client input."""
    require(first > 0 and 1 <= count <= 30000, "invalid range")
    program = []
    with path.open() as rows:
        for line in rows:
            r = json.loads(line)
            if program and r.get("event") == "client_rx":
                raise ValueError("client input inside measured idle window")
            m = r.get("message")
            if r.get("event") != "reply" or not isinstance(m, dict) or m.get("diag") != 2:
                continue
            if m["through"] < first:
                continue
            require(m["lost"] == 0 and "tos" not in m and
                    m["through"] == m["after"] + len(m["calls"]), "incomplete hardware page")
            owners = dict(m["pterm_owners"])
            for i, (_stamp, op) in enumerate(m["calls"]):
                n = m["after"] + i + 1
                if n < first:
                    continue
                require(n == first + len(program) and op in (OPEN, EXIT), f"bad drive entry {n}")
                require(owners.get(i) == (OWNER if op == EXIT else None), f"wrong owner at {n}")
                program.append(op)
                if len(program) == count:
                    require(program[0] == EXIT and OPEN in program, "start on an exit, include an open")
                    return program
    raise ValueError(f"only {len(program)} usable calls")


def scripts(work, sequence, btst, caller):
    """Only touch one high byte of the stacked SR, from BTST to the branch."""
    positions = [i for i, op in enumerate(sequence) if op == EXIT]
    arm = ""
    for j in reversed(range(len(positions))):
        n = positions[j]
        span = n - (positions[j-1] if j else -1)
        skip = "" if span == 1 else f" :{span}"
        label = f"p{n:05d}"
        (work/(label+"b.ini")).write_text(
            f"savebin {label}.read $85dc #8\nmemwrite b $85dc $03\n"
            f"savebin {label}.back $85dc #8\n"+arm)
        (work/(label+"a.ini")).write_text(
            f"savebin {label}.base $85dc #8\nmemwrite b $85dc $23\n"
            f"b pc = #{btst+4} :trace :once :file {label}b.ini\n")
        arm = (f"b pc = #{btst} && a7 = $85dc && ($85de).l = #{caller}"
               f"{skip} :trace :once :file {label}a.ini\n")
    return arm.strip(), positions


def verify_frames(work, positions, caller):
    normal = struct.pack(">HIH", 0x0300, caller, 0)
    changed = struct.pack(">HIH", 0x2300, caller, 0)
    for n in positions:
        for suffix, expected in (("base", normal), ("read", changed), ("back", normal)):
            path = work/f"p{n:05d}.{suffix}"
            require(path.read_bytes() == expected, f"unexpected stacked status or PC in {path.name}")


def replay(work, fd, radio, arm, program, control, caller):
    """Collect the emitted drive calls, retaining every diagnostic record."""
    start = time.monotonic()
    last_radio = last_progress = start
    stop = start + 20 + .4 * len(program)
    cursor = sample(fd, {"diag": 1})["drive_seq"]
    hatari_command(work/"hatari.fifo", "hatari-debug "+arm)
    expected = [op for v in program for op in (
        [v] if control or v == OPEN else [REPORT, OPEN])]
    expected.extend([OPEN, OPEN, OPEN])
    index = prefix = corrections = 0
    gap = 0
    stamp_before = None
    with (work/"pages.jsonl").open("x", buffering=1) as out:
        while index < len(expected):
            now = time.monotonic()
            require(now < stop, f"timeout after {index} calls")
            if last_radio == start or now - last_radio > 45:
                # The Linux build uses the same "pico" diag=1 response as
                # the MCU. Check the shared history cursor on both links.
                low = sample(fd, {"diag": 1})
                status = sample(radio, {"diag": 1})
                high = sample(fd, {"diag": 1})
                require(low["source"] == status["source"] == high["source"] == "pico"
                        and low["drive_seq"] <= status["drive_seq"] <= high["drive_seq"]
                        and low["ms"] <= status["ms"] <= high["ms"], "inconsistent radio history")
                last_radio = now
            page = sample(fd, {"diag": 2, "after": cursor})
            out.write(json.dumps(page, separators=(",", ":"))+"\n")
            require(not page["lost"] and "tos" not in page and
                    page["through"] == cursor + len(page["calls"]), f"bad page at {cursor}")
            cursor = page["through"]
            frames = {i: fields for i, *fields in page.get("frames", [])}
            owners = dict(page["pterm_owners"])
            for i, (stamp, op) in enumerate(page["calls"]):
                if stamp_before is not None:
                    gap = max(gap, stamp-stamp_before)
                stamp_before = stamp
                if not index and op == OPEN:
                    prefix += 1
                    require(prefix <= 3, "first changed read never happened")
                    continue
                if index == len(expected):
                    require(op == OPEN, "unexpected call after replay")
                    continue
                require(op == expected[index], f"call {index}: got {op:#x}, expected {expected[index]:#x}")
                if op == REPORT:
                    kind, pc, sr, command, addr = frames.pop(i)
                    require((kind, pc, sr, command, addr) == (2, caller, 0x0300, 0x3d, 0x90a4c),
                            f"incorrect dispatch evidence {index}")
                    corrections += 1
                if op == EXIT:
                    require(owners.pop(i) == OWNER, f"wrong exit owner {index}")
                index += 1
            require(not frames and not owners, "extra diagnostic or exit owner")
            if now - last_progress > 30:
                print(f"{index}/{len(expected)} drive calls, {corrections} corrections", flush=True)
                last_progress = now
            if not page["calls"]:
                time.sleep(.18)
    require(corrections == (0 if control else program.count(EXIT)), "missed dispatch evidence")
    return dict(prefix=prefix, calls=index, corrections=corrections, max_gap_ms=gap,
                elapsed=time.monotonic()-start)


def run(args):
    program = plan(args.incident, args.first, args.count)
    require(sha256(args.tos.read_bytes()).hexdigest() == TOS, "wrong TOS")
    require(sha256((args.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC and
            sha256((args.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF, "wrong desktop")
    firmware = args.firmware/"build"
    meta = json.loads((firmware/"guest.json").read_text())
    raw = args.guest.read_bytes()
    require(args.control != bool(meta.get("idle_guard")) and
            sha256(raw).hexdigest() == meta["guest_sha256"] and
            sha256((firmware/"drives-emulator.mdfw").read_bytes()).hexdigest() == meta["plugin_sha256"],
            "wrong matched pair of firmware images")
    caller = 0x849b8 if args.control else 0x8d1c0
    btst = site(raw, "0817 0005 6606 4e68 3010" if args.control else "0817 0005 6622 4e68 3010")
    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (fd, net, codec):
        wire, radio = Desktop(fd, codec), Desktop(net, codec)
        require(wire.send(["hello"])[1]["version"]["rom"] == "d331af30", "wrong running ROM")
        arm, positions = scripts(args.work, program, btst, caller)
        (args.work/"positions.json").write_text(json.dumps(positions)+"\n")
        print(f"Replaying {len(program)} calls, {len(positions)} transient reads", flush=True)
        time.sleep(1)
        result = replay(args.work, fd, net, arm, program, args.control, caller)
        verify_frames(args.work, positions, caller)
        for link in (radio, wire):
            require(link.send(["crash"])[1]["crash"] == {"present": False}, "saved fault after replay")
        radio.send(["move 400 127"])
        reply = wire.send(["hello"])[1]
        require((reply["x"], reply["y"]) == (400, 127), "USB did not see the Wi-Fi move")
        result.update(positions=len(positions), input_calls=len(program), control=args.control,
                      first=args.first, owner=OWNER if args.control else None,
                      physical_sha256=sha256(args.incident.read_bytes()).hexdigest())
        (args.work/"result.json").write_text(json.dumps(result)+"\n")
        print("PASS", result)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for opt in ("tos", "firmware", "seed", "drive", "disk", "bench", "hatari",
                "guest", "work", "incident"):
        cli.add_argument("--"+opt, type=lambda s: Path(s).resolve(), required=True)
    cli.add_argument("--control", action="store_true")
    cli.add_argument("--first", type=int, required=True)
    cli.add_argument("--count", type=int, required=True)
    run(cli.parse_args())
