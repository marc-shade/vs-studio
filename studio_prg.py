"""Encode TOS longword relocations and replay them against an independently linked image."""

import re
import struct
import subprocess


def add_relocations(prg, elf, rebased, base):
    relocs = subprocess.check_output(["m68k-linux-gnu-readelf", "-rW", elf], text=True)
    offsets = sorted(
        int(m[1], 16)
        for m in re.finditer(
            r"^([0-9a-fA-F]+)\s+\S+\s+R_68K_32\s+", relocs, re.MULTILINE
        )
    )
    image = prg.read_bytes()
    program = bytearray(image[28:-4])
    if len(rebased) > len(program):
        raise ValueError("Linked file exceeds PRG image")
    expected = rebased.ljust(len(program), b"\0")
    previous = 0
    table = bytearray()
    for offset in offsets:
        if offset + 4 > len(program) or offset % 2:
            raise ValueError(f"Invalid Atari relocation at {offset:#x}")
        old = struct.unpack_from(">I", program, offset)[0]
        new = struct.unpack_from(">I", expected, offset)[0]
        if old == new:  # Absolute assembler constants
            continue
        if new != (old + base) & 0xFFFFFFFF or offset <= previous:
            raise ValueError(f"Non-relocatable address at {offset:#x}")
        struct.pack_into(">I", program, offset, new)
        if not table:
            table.extend(struct.pack(">I", offset))
        else:
            delta = offset - previous
            while delta > 254:
                table.append(1)
                delta -= 254
            table.append(delta)
        previous = offset
    if program != expected:
        raise ValueError("TOS relocation replay differs from linked reference")
    prg.write_bytes(image[:-4] + (table + b"\0" if table else bytes(4)))
