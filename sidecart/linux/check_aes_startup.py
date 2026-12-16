"""Validate GEM startup in a real 1 MiB Hatari boot with optional stack protection."""
import argparse
import json
from pathlib import Path
import re
import struct

from .check_boot_trace import timeline


def word(data, index):
    return struct.unpack_from(">H", data, index)[0]


def longword(data, index):
    return struct.unpack_from(">I", data, index)[0]


def check(path, expected, detailed):
    ram = (path / "ram.bin").read_bytes()
    if len(ram) != 1 << 20:
        raise ValueError("incomplete RAM image")
    raw = (path / "hatari.log").read_text(errors="replace")
    if re.search(r"bus error|address error|illegal instruction|double fault|cpu halted", raw, flags=re.I):
        raise ValueError("exception reported in Hatari log")
    samples = [json.loads(l) for l in (path / "events.jsonl").read_text().splitlines()]
    if samples[-1]["event"] != "end" or samples[-2]["event"] != "sample":
        raise ValueError("incomplete capture")
    counts = [x["gem"]["opens"] for x in samples if x.get("gem", {}).get("opens")]
    if not counts or counts[-1] < 3 or counts[-1] != samples[-2]["gem"]["opens"]:
        raise ValueError("GEM did not reach the poll loop")
    if len(counts) > 1 and counts[-1] <= counts[-2]:
        raise ValueError("GEM stopped polling")
    if ram[0x44c] != 1 or longword(ram, 0x380):
        raise ValueError("expected ST Medium and empty TOS fault record")
    out = dict(name=path.name, opens=counts[-1], resolution=ram[0x44c])
    base = ram.find(b"MS03")
    if expected:
        if not 0x800 <= base < len(ram)-2056 or ram[base+2052:base+2056] != b"AES3":
            raise ValueError("missing or damaged AES stack markers")
        if base & 1 or base < longword(ram, 0x432) or base + 2056 > longword(ram, 0x436):
            raise ValueError("AES stack outside user memory")
        # ROM signature $fd91de pushes the current stack and the Super
        # opcode. The startup code does not use that argument again.
        if word(ram, 0x6188) != 0x20 or longword(ram, 0x618a) != base + 2046:
            raise ValueError("Super did not receive the private stack")
        if tuple(longword(ram, n) for n in (0x70, 0x114, 0x118)) != (0xfc0634, 0xfc2f1e, 0xfc281c):
            raise ValueError("unexpected VBL, Timer C or ACIA vector")
        if not any(ram[base+4:base+2052]):
            raise ValueError("reserved stack was never used")
        out.update(base=hex(base), arg=hex(longword(ram, 0x618a)))
        if detailed:
            out.update(timeline(path/"trace.log"))
            if out["serviced"] is None:
                raise ValueError("no ACIA service after startup")
    elif base != -1 or b"AES3" in ram:
        raise ValueError("unexpected reservation on non-target ROM")
    return out


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--non-target", action="store_true")
    parser.add_argument("--timeline", action="store_true", help="also need detailed MFP and raw MIDI traces")
    parser.add_argument("boot", type=Path, nargs="+")
    opts = parser.parse_args()
    if opts.non_target and opts.timeline:
        parser.error("the timeline uses ROM-specific interrupt addresses")
    bad = []
    for boot in opts.boot:
        try:
            print(json.dumps(check(boot, not opts.non_target, opts.timeline)))
        except (IndexError, KeyError, OSError, ValueError) as exc:
            print(f"FAIL {boot.name}: {exc}")
            bad.append(boot.name)
    if bad:
        raise SystemExit("rejected " + ", ".join(bad))
    print(f"PASS {len(opts.boot)} complete GEM boots")
