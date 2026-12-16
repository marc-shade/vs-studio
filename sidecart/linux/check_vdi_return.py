"""Check the repeated TOS 1.00 display-startup failure against a real relay log.

--prepare emits Hatari debugger commands for a new, isolated capture. No
serial port, network or physical machine is used. --check requires all
breakpoints, data changes, fault records, final return and live GEM polls.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import re
import struct

from ..tos_records import decode


def longword(data, offset):
    return struct.unpack_from(">I", data, offset)[0]


def exits(path):
    records = []
    with path.open() as log:
        for line in log:
            r = json.loads(line)
            page = r.get("message")
            if r.get("event") == "reply" and isinstance(page, dict) and "tos" in page:
                detail, raw = decode(page)
                records.append((detail["number"], raw))
    boot = records[5:13]
    if (len(boot) != 8 or [n for n, _ in boot] != list(range(6, 14))
            or any(raw[68] != 4 or raw[76:78] != b"\x23\x04" or
                   longword(raw, 78) not in (0x20, 0x80000020) or
                   longword(raw, 64) != 0x7a1c for _, raw in boot)):
        raise ValueError("expected the eight saved display-startup records")
    return [raw for _, raw in boot]


def verify_inputs(opts):
    # The debugger addresses are valid for this one unmodified image.
    if sha256(opts.tos.read_bytes()).hexdigest() != (
            "5003ba9cb0ff1af57163a1a2fbe78e61fa6a8781d9721917778eb1b608828b80"):
        raise ValueError("not the measured ST TOS 1.00 image")
    raw = opts.guest.read_bytes()
    manifest = json.loads((opts.firmware / "build/guest.json").read_text())
    plugin = opts.firmware / "build/drives-emulator.mdfw"
    if (sha256(raw).hexdigest() != manifest["guest_sha256"]
            or sha256(plugin.read_bytes()).hexdigest() != manifest["plugin_sha256"]):
        raise ValueError("guest or plugin mismatch")
    index = bytes.fromhex("203b 0006 6000")
    at = raw.index(index, 0x1000, 0x1300)
    addr = longword(raw, at + 8)
    if not 0xfa1000 < addr < 0xfa2a00 or longword(raw, at + 8 + 4*0x4c) != addr:
        raise ValueError("missing Pterm0/Pterm table entries")
    return addr


def generate(opts, handler):
    d = opts.work
    if d.exists() or not re.fullmatch(r"[/A-Za-z0-9._-]+", str(d)):
        raise ValueError("use a fresh debugger-safe directory")
    folder = d.with_name(d.name + "-vdi")
    folder.mkdir(mode=0o700)
    current = folder / "start.ini"
    prefix = (f"b pc = $fc4d86 && a4 < #6 :once :trace :file {folder}/halt.ini\n")
    (folder / "halt.ini").write_text(f"cpureg\nsavebin {d}/halt.bin #0 #1048576\n")
    for n in range(opts.count + 1):
        read = folder / f"read-{n}.ini"
        # Match the VDI caller as well as the RTS. Other screen clears
        # must not trigger the injection, even on another resolution.
        current.write_text(prefix + "b pc = $fca4a0 && a7 = $7a1a && a6 = $7a56"
                           f" :once :trace :file {read}\n")
        lines = f"cpureg\nsavebin {d}/entry-{n}.bin #0 #1048576\n"
        if n == opts.count:
            lines += f"b pc = $fcb696 :once :trace :file {folder}/ok.ini\n"
        else:
            current = folder / f"exit-{n}.ini"
            lines += ("memwrite b $7a1c $f6\n"
                      f"savebin {d}/changed-{n}.bin #0 #1048576\n"
                      f"b pc = ${handler:x} :once :trace :file {current}\n")
            prefix = f"cpureg\nsavebin {d}/fault-{n}.bin $380 #108\n"
        read.write_text(lines)
    (folder / "ok.ini").write_text(f"cpureg\nsavebin {d}/return.bin #0 #1048576\n")
    print(folder / "start.ini")


def verify(opts):
    d = opts.work
    log = (d / "hatari.log").read_text(errors="replace")
    if (d / "halt.bin").exists() or re.search(
            r"bus error|address error|halt dialog|cpu halted|double fault", log, re.I):
        raise ValueError("secondary guest failure despite capture process completion")
    if str(opts.firmware / "build/drives-emulator.mdfw") not in log:
        raise ValueError("missing selected emulator plugin")
    if (log.count("> memwrite b $7a1c $f6") != opts.count or
            len(list(d.glob("fault-*.bin"))) != opts.count or
            len(list(d.glob("entry-*.bin"))) != opts.count + 1):
        raise ValueError("incorrect number of injections, records or attempts")
    expected = exits(opts.incident) if opts.count else []
    screens = set()
    for n in range(opts.count + 1):
        before = (d / f"entry-{n}.bin").read_bytes()
        if (len(before) != 1 << 20 or before[0x7a1a:0x7a22] != bytes.fromhex("00fcb69600000000")
                or before[0x44c] != 1 or longword(before, 0x436) != 0xf8000):
            raise ValueError(f"wrong TOS return address or display geometry on attempt {n}")
        base = longword(before, 0x44e)
        if ((opts.lower and not (longword(before, 0x432) <= base <= 0x80000-32000))
                or (not opts.lower and base != 0xf8000)
                or base & 255 or before[base:base+32000] != bytes(32000)):
            raise ValueError(f"unexpected screen clear at {base:#x}")
        screens.add(base)
        if n == opts.count:
            break
        altered = (d / f"changed-{n}.bin").read_bytes()
        if altered != before[:0x7a1c] + b"\xf6" + before[0x7a1d:]:
            raise ValueError(f"injection {n} was not exactly the selected D14 change")
        observed = (d / f"fault-{n}.bin").read_bytes()
        # 82 bytes through the complete 68000 exception frame. The next
        # 26 bytes are stack contents beyond the frame and vary with IRQs.
        # A0 is the end of the clear, so relocation changes its value.
        target = bytearray(expected[n])
        struct.pack_into(">I", target, 36, base + 32000)
        delta = [i for i, (a, b) in enumerate(zip(observed, target, strict=True)) if a != b]
        if (any(i < 82 and i != 78 for i in delta)
                or longword(observed, 78) not in (0x20, 0x80000020)):
            raise ValueError(f"register or frame mismatch {n}, byte offsets {delta}")
        print(f"record {n+6}, stacked PC {longword(observed, 78):08x}, "
              f"saved PC high byte differs {78 in delta}, "
              f"post-frame differences {[i for i in delta if i >= 82]}")
    back = (d / "return.bin").read_bytes()
    final = (d / "ram.bin").read_bytes()
    if (len(back) != 1 << 20 or len(final) != len(back) or len(screens) != 1
            or longword(back, 0x44e) not in screens or longword(final, 0x44e) not in screens
            or final[0x44c] != 1 or back[0x7a1a:0x7a1e] != bytes.fromhex("00fcb696")):
        raise ValueError("missing stable display after the unaltered return")
    retained = final[0x380:0x3ec]
    if ((opts.count and retained != (d/f"fault-{opts.count-1}.bin").read_bytes())
            or (not opts.count and longword(final, 0x380))):
        raise ValueError("unexpected terminal TOS record")
    if opts.stack:
        start = final.index(b"MS03")
        if (final[start+2052:start+2056] != b"AES3" or longword(final, 0x618a) != start+2046
                or (opts.lower and start+2056+1024+72 > min(screens))):
            raise ValueError("AES guard, Super argument or separate screen region missing")
    samples = [json.loads(line) for line in (d / "events.jsonl").read_text().splitlines()]
    if samples[-1]["event"] != "end" or not all(x["event"] == "sample" for x in samples[-3:-1]):
        raise ValueError("incomplete boot capture")
    polls = [s["gem"]["opens"] for s in samples[-3:-1]]
    if not 3 <= polls[0] < polls[1]:
        raise ValueError("GEM stopped polling")
    print(f"PASS {opts.count} changed returns, normal return on attempt {opts.count+1}, "
          f"screen {min(screens):#x}, live GEM polls {polls}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "guest", "incident"):
        parser.add_argument("--"+field, type=lambda p: Path(p).resolve(), required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--prepare", action="store_true")
    mode.add_argument("--check", action="store_true")
    parser.add_argument("--count", choices=(0, 1, 8), type=int, required=True)
    parser.add_argument("--lower", action="store_true")
    parser.add_argument("--stack", action="store_true")
    opts = parser.parse_args()
    handler = verify_inputs(opts)
    if opts.prepare:
        generate(opts, handler)
    else:
        verify(opts)


if __name__ == "__main__":
    main()
