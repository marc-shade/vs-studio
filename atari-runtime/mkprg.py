#!/usr/bin/env python3
"""mkprg.py ELF BIN OUT [NM]

Wrap a flat, position-independent m68k binary as a TOS program: the 28-byte
PRG header, then text and data as objcopy emitted them, then an empty
relocation table (one zero longword). The section sizes come from the
_etext/_edata/_end symbols the linker script defines, read with nm.
"""
import struct
import subprocess
import sys


def main(argv):
    if len(argv) < 4:
        print(__doc__, file=sys.stderr)
        return 2
    elf, binp, out = argv[1:4]
    nm = argv[4] if len(argv) > 4 else "m68k-linux-gnu-nm"
    syms = {}
    res = subprocess.run([nm, elf], check=True, capture_output=True, text=True)
    for row in res.stdout.splitlines():
        parts = row.split()
        if len(parts) == 3:
            syms[parts[2]] = int(parts[0], 16)
    base = syms.get("_base", 0)
    etext, edata, end = (syms[k] - base for k in ("_etext", "_edata", "_end"))
    start = syms["_start"] - base
    if start != 0:
        print(f"_start is at {start:#x}, not 0: fix the section order", file=sys.stderr)
        return 1
    with open(binp, "rb") as f:
        body = f.read()
    if len(body) < edata:
        body += b"\0" * (edata - len(body))
    body = body[:edata]
    tlen, dlen, blen = etext, edata - etext, end - edata
    header = struct.pack(">HIIIIIIH", 0x601A, tlen, dlen, blen, 0, 0, 0, 0)
    with open(out, "wb") as f:
        f.write(header)
        f.write(body)
        f.write(b"\0\0\0\0")
    print(f"{out}: text {tlen} data {dlen} bss {blen} bytes, {28 + len(body) + 4} on disk")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
