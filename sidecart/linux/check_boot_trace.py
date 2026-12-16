"""Check the actual TOS interrupt timeline, GEM progress and final ST memory.

Consumes Hatari --trace acia,ikbd_cmds,mfp_write,midi,midi_raw, a final
1 MiB ram.bin, and a matching completed sequence of diagnostic samples.
No MIDI, filesystem or remote commands are sent by the verifier.
"""
import argparse
import json
import mmap
from pathlib import Path
import re
import struct

MIDI_ON = b"midi write fffc04 cr=0x95 "
IRQ_HIGH = b"midi update irq irq_new=1 "
IRQ_LOW = b"midi update irq irq_new=0 "
ENABLE = b"mfp write ierb fffa09=0x60 "
AER = re.compile(rb"mfp write aer fffa03=0x([a-f0-9]+) [^\n]* pc=([a-f0-9]+) ")
SERVICE = re.compile(rb"mfp write isrb fffa11=0x[0-9a-f]+ [^\n]* pc=fc283c ")


def timeline(path):
    with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        start = data.rfind(MIDI_ON)
        enable = data.find(ENABLE, start)
        if start < 0 or enable < 0:
            raise ValueError(f"{path}: missing MIDI init or interrupt enable")
        high = data.rfind(IRQ_HIGH, start, enable)
        low = data.rfind(IRQ_LOW, start, enable)
        first = SERVICE.search(data, enable)
        writes = [(match.start(), int(match[1], 16), int(match[2], 16) & 0xffffff)
                  for match in AER.finditer(data, enable)]
        if writes:
            if (len(writes) != 2 or [v for _, v, _ in writes] != [16, 0] or
                    any(not 0xfa0000 <= pc < 0xfa0800 for _, _, pc in writes) or
                    writes[0][2] + 6 != writes[1][2] or not first or
                    first.start() <= writes[-1][0]):
                raise ValueError(f"{path}: unexpected AER transitions or missing service")
        return dict(midi_init=start, enable=enable, pending=high > low,
                    recovery=[hex(pc) for _, _, pc in writes],
                    serviced=first.start() if first else None)


def vector(ram, image):
    if image.count(b"XBRAMSV2") != 1:
        raise ValueError("expected one MSV2 routine")
    pos = image.index(b"XBRAMSV2")
    code = image[pos:image.index(bytes.fromhex("2e57 205f 4e73"), pos, pos + 128)+6]
    entry = struct.unpack_from(">I", ram, 0x70)[0]
    base = entry - 12
    if not 2068 <= base <= len(ram) - len(code) or entry & 1:
        raise ValueError("VBL vector outside RAM")
    if ram[base:base+len(code)] != code:
        raise ValueError("resident interrupt routine differs from the cartridge")
    if ram[base-2056:base-2052] != b"MS02":
        raise ValueError("damaged stack guard")
    count = struct.unpack_from(">I", ram, base - 4)[0]
    if not count or ram[0x118:0x11c] != bytes.fromhex("00fc281c"):
        raise ValueError("missing stack switch or changed ACIA vector")
    return dict(vbl=hex(entry), switches=count, bytes_checked=len(code))


def inspect(root, image=None):
    samples = [json.loads(line) for line in (root/"events.jsonl").read_text().splitlines()]
    if not samples or samples[-1]["event"] != "end":
        raise ValueError(f"{root}: missing final event")
    final = samples[-2]
    ram = (root/"ram.bin").read_bytes()
    if len(ram) != 1048576 or final["event"] != "sample":
        raise ValueError(f"{root}: missing sample or truncated RAM")
    log = (root/"hatari.log").read_text(errors="replace")
    fault = re.search(r"(?im)^.*(?:bus error|address error|illegal instruction|double fault|cpu halted).*$", log)
    result = dict(name=root.name, **timeline(root/"trace.log"), opens=final["gem"]["opens"],
                  resolution=ram[0x44c], exception=ram[0x380:0x384].hex(),
                  fault=fault[0] if fault else None)
    if image:
        result.update(vector(ram, image))
    return result


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, help="also verify the relocated MSV2 code")
    parser.add_argument("--report-only", action="store_true", help="show observed failures without requiring a successful desktop")
    parser.add_argument("boot", type=Path, nargs="+")
    opts = parser.parse_args()
    image = opts.image.read_bytes() if opts.image else None
    if image is not None and not image.startswith(bytes.fromhex("abcdef42")):
        raise SystemExit("wrong cartridge header")
    bad = []
    for root in opts.boot:
        seen = inspect(root, image)
        print(json.dumps(seen))
        if (seen["resolution"] != 1 or seen["opens"] < 3 or seen["fault"] or
                seen["exception"] != "00000000" or not seen["serviced"]):
            bad.append(root.name)
    if bad and not opts.report_only:
        raise SystemExit("boot acceptance failed for " + ", ".join(bad))
    print(json.dumps(dict(total=len(opts.boot), rejected=bad)))
