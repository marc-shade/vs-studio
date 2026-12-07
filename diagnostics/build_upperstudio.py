"""Place a relocatable Studio image in the upper half of a 1 MiB 1040ST."""
import argparse
import os
from pathlib import Path
import struct
import subprocess
import tempfile

from build_loadcheck import layout

GAP = 512 * 1024


def build(original, output):
    text, data, _, offsets = layout(original)
    end = 28 + text + data
    header = bytearray(original[:28])
    struct.pack_into(">I", header, 2, text + GAP)
    payload = bytearray(original[28:end])
    table = bytearray(original[end:])
    for offset in offsets:
        value, = struct.unpack_from(">I", payload, offset)
        struct.pack_into(">I", payload, offset, (value + GAP) & 0xffffffff)
    if offsets:
        # Only the first relocation is absolute within TEXT. All subsequent
        # table entries describe distances between adjacent relocations.
        struct.pack_into(">I", table, 0, offsets[0] + GAP)
    source = Path(__file__).with_name("upperstudio.S").resolve()
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        work = Path(tmp)
        subprocess.run(["m68k-linux-gnu-as", "-m68000", "--defsym", f"gap={GAP}",
                        "-o", "entry.o", source], cwd=work, check=True)
        subprocess.run(["m68k-linux-gnu-ld", "-Ttext=0", "-o", "entry.elf", "entry.o"], cwd=work, check=True)
        subprocess.run(["m68k-linux-gnu-objcopy", "-j", ".text", "-O", "binary", "entry.elf", "entry.bin"],
                       cwd=work, check=True)
        entry = (work / "entry.bin").read_bytes()
        if not 0 < len(entry) <= GAP:
            raise ValueError("Invalid upper-RAM entry size")
        image = header + entry.ljust(GAP, b"\0") + payload + table
        if layout(image)[3] != [GAP + off for off in offsets]:
            raise ValueError("Shifted relocation table failed verification")
        staged = work / "UPPER.PRG"
        staged.write_bytes(image)
        os.link(staged, output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("studio_prg", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.studio_prg.read_bytes(), args.output.resolve())
