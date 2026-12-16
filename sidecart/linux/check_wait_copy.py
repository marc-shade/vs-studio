"""Reproduce the wait-code failure on a private 1 MiB TOS 1.00 guest.

Compare a clean run and a deliberate post-copy change with captured evidence.
Only two known read-only RC1 requests are accepted from the local log.
"""
import argparse
import hashlib
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from .check_accessory_pc import send
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def last_queries(src):
    requests = {}
    with src.open() as stream:
        for line in stream:
            row = json.loads(line)
            if row.get("event") not in ("wifi_tx", "usb_tx"):
                continue
            m = row.get("message")
            if not isinstance(m, dict) or "gem" not in m or "cmd" not in m:
                continue
            value = (row["event"], bytes.fromhex(m["cmd"]))
            if requests.setdefault(row["id"], value) != value:
                raise ValueError("request ID reused for a different command or link")
    return list(requests.items())[-2:]


def retained(rows):
    return [bytes.fromhex(page["tos"]["hex"]) for page in rows if "tos" in page]


def physical(src):
    with src.open() as stream:
        frames = retained(r["message"] for r in map(json.loads, stream)
                          if r.get("event") == "reply" and isinstance(r.get("message"), dict)
                          and r["message"].get("diag") == 2)
    if (len(frames) < 5 or [r[68] for r in frames[:5]] != [2, 3, 2, 2, 2]
            or frames[0][78:90].hex() != "48422e3c4e7523080000a794"):
        raise ValueError("expected the A794 bus fault and four subsequent RTE faults")
    return frames[:5]


def locations(rom, write):
    # Locate the last DBF of the initial copy, not the later repair loop.
    sync = bytes.fromhex("4842 " + ("2c3c" if write else "2e3c") +
                         " 0006 ffff 7000 b491 6608 b4b9 00fa 8204 6606 " +
                         ("5386" if write else "5387") + " 66f0 5380 4a40 4e75")
    copies = []
    for pos in range(0, len(rom) - 12, 2):
        if rom[pos:pos+2] != bytes.fromhex("43f9"):
            continue
        src = int.from_bytes(rom[pos+2:pos+6], "big") - 0xfa0000
        if rom[src:src+len(sync)] != sync:
            continue
        if rom[pos+6:pos+16] != bytes.fromhex("e24f 5347 34d9 51cf fffc"):
            continue
        # RTC and the floppy driver have the same timeout and a different
        # buffer. Only GEMDRIVE looks up its private stack at $FA8260.
        if bytes.fromhex("2679 00fa 8260") not in rom[max(0, pos-48):pos]:
            continue
        copies.append((0xfa0000 + pos + 16, sync))
    if len(copies) != 1:
        raise ValueError("unexpected wait loop layout")
    return copies[0]


def run(args):
    w = args.work
    fifo = w / "hatari.fifo"
    rom = args.guest.read_bytes()
    manifest = json.loads((args.firmware / "build/guest.json").read_text())
    guarded = bool(manifest.get("trap_check"))
    if manifest["guest_sha256"] != hashlib.sha256(rom).hexdigest():
        raise ValueError("guest differs from compiled plugin")
    if (args.mode == "control" and guarded
            or args.mode in ("repair", "persistent") and not guarded):
        raise ValueError("incorrect plugin for this test")
    requests = last_queries(args.queries)
    captured = physical(args.incident)

    def arm(label, condition, extra=""):
        filename = label + ".ini"
        (w / filename).write_text(
            f"cpureg\nsavebin {label}.bin #0 #1048576\n{extra}\n")
        hatari_command(fifo, f"hatari-debug b {condition} :trace :once :file {filename}")

    def read(label):
        path = w / (label + ".bin")
        wait_for(lambda: path.exists() and path.stat().st_size == 1 << 20,
                 6, label + " did not execute")
        return path.read_bytes()

    with boot(args, lambda root: root.is_dir()) as (usb, net, codec):
        links = {"usb_tx": Desktop(usb, codec), "wifi_tx": Desktop(net, codec)}
        required = (("usb_tx", "crash"), ("wifi_tx", "hello"))
        for (token, (link, data)), (expected, command) in zip(requests, required, strict=True):
            if link != expected or data != codec.make_batch(token[:8], int(token[8:], 16), [command]):
                raise ValueError("unexpected request pair")
            send(links[link], codec, token, command)
        time.sleep(2)
        cursor = sample(usb, {"diag": 1})["drive_seq"]

        def trace(label):
            nonlocal cursor
            stop = sample(usb, {"diag": 1})["drive_seq"]
            pages = []
            while cursor < stop:
                page = sample(usb, {"diag": 2, "after": cursor})
                if (page.get("lost") or not page["calls"] or page["through"] !=
                        cursor + len(page["calls"])):
                    raise ValueError("incomplete drive trace")
                cursor = page["through"]
                pages.append(page)
            (w / (label + ".json")).write_text(json.dumps(pages, indent=2) + "\n")
            return pages, [op for page in pages for _, op in page["calls"]]

        def check_copy(label, offset, write=True):
            pc, routine = locations(rom, write)
            dest = 0xa524 if write else 0xa500
            addr = dest + offset
            before, execute = label + "-copied", label + "-fetch"
            op = "$43d" if write else "$43e"
            # Save the modified memory before letting the processor resume.
            edit = ""
            if args.mode != "clean":
                edit = (f"memwrite w #{addr} $ffff\n"
                        f"savebin {label}-fault.bin #0 #1048576")
            arm(execute, f"pc = #{dest} && d0 & $ffff = {op}")
            arm(before, f"pc = #{pc} && d0 & $ffff = {op}", edit)
            if not write:
                links["usb_tx"].send(["hello"])
            ram = read(before)
            if ram[dest:dest+len(routine)] != routine or ram[0x380:0x384] != bytes(4):
                raise ValueError("expected an intact copy and clean TOS record before injection")
            if edit:
                changed = read(label + "-fault")
                expected = ram[:addr] + b"\xff\xff" + ram[addr+2:]
                if changed != expected or expected == ram:
                    raise ValueError("injection differs from selected word")
            at_fetch = read(execute)[dest:dest+len(routine)]
            if args.mode == "control":
                if at_fetch != expected[dest:dest+len(routine)]:
                    raise ValueError("control never executed the changed code")
            elif at_fetch != routine:
                raise ValueError("executing a corrupt wait buffer")
            time.sleep(1.1 if args.mode == "control" else .85)
            pages, calls = trace(label)
            if args.mode == "control":
                actual = retained(pages)
                if len(actual) < 5 or actual[1:5] != captured[1:5]:
                    raise ValueError("secondary faults differ from the physical ST")
                delta = [(i, x, y) for i, (x, y) in enumerate(zip(captured[0], actual[0], strict=True))
                         if x != y]
                if any((i, x ^ y) not in ((7, 0xc2), (15, 16), (85, 16))
                       for i, x, y in delta):
                    raise ValueError(f"unexpected first fault differences {delta}")
                first_exit = calls.index(0x44c)
                if not first_exit or calls[first_exit-1] != 0x43d:
                    raise ValueError("failure was not preceded by Fopen")
                print("REPRODUCED", label, "first record differences (offset, bench, Hatari)",
                      delta, "next four records identical")
            else:
                if 0x44c in calls or retained(pages) or calls.count(0x43d) < 3:
                    raise ValueError(f"polling did not continue cleanly {calls}")
                if write and set(calls) != {0x43d}:
                    raise ValueError(f"unexpected request during idle poll {calls}")
                if not write:
                    # hello reads CMD.TXT, refreshes KEYTBL.BIN, then writes
                    # ACK.TMP and renames it. A poll before the Pico consumes
                    # the reply can reread CMD.TXT without executing it again.
                    read_file = [0x43d, 0x481, 0x43e]
                    replace_file = [0x441, 0x43c, 0x488, 0x43e]
                    transaction = read_file + 2 * replace_file + [0x441, 0x456]
                    begin = calls.index(0x481) - 1
                    if (begin < 0 or any(op != 0x43d for op in calls[:begin])
                            or calls[begin:begin+len(transaction)] != transaction):
                        raise ValueError(f"unexpected hello transaction {calls}")
                    tail = calls[begin+len(transaction):]
                    while tail[:len(read_file)] == read_file:
                        tail = tail[len(read_file):]
                    if any(op != 0x43d for op in tail):
                        raise ValueError(f"extra work after hello {calls}")
                    if (w/"sd/hd/REMOTE/KEYTBL.BIN").stat().st_size != 384:
                        raise ValueError("incomplete keyboard table")
                print("PASS", label, "intact at execution,", len(calls), "drive calls")

        if args.mode == "persistent":
            # Change every copy and every repair until one complete Fopen
            # has exhausted its retries, before it sends a single request.
            pc, routine = locations(rom, True)
            failure = bytes.fromhex("70a6 6000")
            if (rom.count(failure) != 1
                    or rom[pc-0xfa0000:pc-0xfa0000+4] != bytes.fromhex("91c8 43fa")):
                raise ValueError("unknown verified wait code or Fopen error return")
            end = 0xfa0000 + rom.index(failure) + 2
            (w/"persistent.ini").write_text("cpureg\nmemwrite w $a524 $ffff\n")
            at_error = f"pc = #{end} && d0 = $ffffffa6"
            arm("first_error", at_error)
            hatari_command(fifo, f"hatari-debug b pc = #{pc+2} && d0 & $ffff = $43d "
                           ":trace :file persistent.ini")
            # Arm asynchronously. A previous regular poll can complete
            # before the debugger installs the first breakpoint. Measure
            # from one actual EIO through the entire following Fopen.
            read("first_error")
            trace("arming")
            arm("exhausted", at_error)
            ram = read("exhausted")
            pages, calls = trace("exhausted")
            hatari_command(fifo, "hatari-debug b all")
            if ram[0xa524:0xa544] != b"\xff\xff" + routine[2:]:
                raise ValueError("did not see the persistent fault")
            if calls or retained(pages):
                raise ValueError(f"command sent despite bad wait buffer {calls}")
            log = (w/"hatari.log").read_text(errors="replace")
            observed = log.split("> savebin first_error.bin ")[1].split("> savebin exhausted.bin ")[0]
            hits = observed.count("> memwrite w $a524 $ffff")
            if hits != 12:
                raise ValueError(f"expected six attempts with one repair each, observed {hits} edits")
            print("PASS persistent error, six local attempts, no bus request, EIO returned")
        else:
            check_copy("entry", 0)
        if args.mode == "control":
            return
        if args.mode == "repair":
            check_copy("compare", 10)
            check_copy("rts", 30)
            check_copy("close", 0, False)
        if links["wifi_tx"].send(["crash"])[1]["crash"]["present"]:
            raise ValueError("saved exception on Wi-Fi")
        if not links["usb_tx"].send(["hello"])[1]["version"]:
            raise ValueError("missing USB reply")
        print("PASS no exception, both links active")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("hatari", "disk", "drive", "seed", "bench", "firmware", "work", "tos",
                  "guest", "queries", "incident"):
        parser.add_argument("--" + field, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--mode", choices=("control", "repair", "clean", "persistent"), required=True)
    run(parser.parse_args())
