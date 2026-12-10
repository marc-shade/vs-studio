"""Make the NOPROBE.PRG control for the cartridge-free 1040ST comparison."""

import argparse
import hashlib
from pathlib import Path

from build_loadcheck import layout


def without_mailbox_probe(program):
    # Bound the symbol offset to the archived control executable. A future link
    # can place studio_control_open elsewhere even with an identical prologue.
    digest = "f8d14e64cb1dc3faed5b64be7cbc6e439a93865dcb482395ea2727b3a9b18be0"
    if hashlib.sha256(program).hexdigest() != digest:
        raise ValueError("Expected the 65,797-byte control PRG from the crash disk")
    entry = 0xC990  # studio_control_open in the matching zero-based ELF
    text_size, _, _, relocations = layout(program)
    if entry + 4 > text_size or any(r < entry + 2 and r + 4 > entry for r in relocations):
        raise ValueError("Function entry is outside text or overlaps a relocation")
    offset = 28 + entry
    if program[offset:offset + 4] != bytes.fromhex("4e56 ff94"):
        raise ValueError("Expected LINK.W A6,#-108 at studio_control_open")
    # LINK and RTS share their first byte. Return before allocating the frame.
    return program[:offset + 1] + b"\x75" + program[offset + 2:]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("control_prg", type=Path)
    parser.add_argument("output_prg", type=Path)
    args = parser.parse_args()
    variant = without_mailbox_probe(args.control_prg.read_bytes())
    with args.output_prg.open("xb") as output:
        output.write(variant)
