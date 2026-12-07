"""Build a load checker for the Studio floppy or the installed C: program."""
import argparse
import json
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SDK = ROOT / "atari-runtime"
BLOCK = 256


def layout(prg):
    magic, text, data, bss, symbols, _, _, absolute = struct.unpack_from(">H6IH", prg)
    end = 28 + text + data
    if magic != 0x601a or not text or absolute or symbols or end + 4 > len(prg):
        raise ValueError("Expected a relocatable VS Studio PRG with no symbol table")
    pos, = struct.unpack_from(">I", prg, end)
    offsets = []
    if pos:
        offsets.append(pos)
        for delta in prg[end + 4:]:
            if not delta:
                break
            pos += 254 if delta == 1 else delta
            if delta != 1:
                offsets.append(pos)
        else:
            raise ValueError("Missing relocation terminator")
    last_end = 0
    for pos in offsets:
        if pos < last_end or pos % 2 or pos + 4 > text + data:
            raise ValueError(f"Invalid relocation at {pos:#x}")
        last_end = pos + 4
    return text, data, bss, offsets


def reference(prg):
    text, data, bss, offsets = layout(prg)
    end = 28 + text + data
    checks = [zlib.crc32(prg[i:min(i + BLOCK, end)]) for i in range(28, end, BLOCK)]
    values = dict(TEXT_BYTES=text, DATA_BYTES=data, BSS_BYTES=bss,
                  FILE_BYTES=len(prg), FILE_CRC=zlib.crc32(prg), BLOCK_BYTES=BLOCK)
    header = "".join(f"#define {key} {value}UL\n" for key, value in values.items())
    for name, words in (("fixups", offsets + [text + data]), ("blocks", checks)):
        header += "static const unsigned long " + name + "[] = {\n"
        for i in range(0, len(words), 8):
            header += ", ".join(f"0x{word:x}UL" for word in words[i:i+8]) + ",\n"
        header += "};\n"
    return header


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--c-studio", action="store_true",
                        help=r"read the reference PRG directly and check C:\VSSTUDIO\VSTUDIO.PRG")
    args = parser.parse_args()
    if args.c_studio:
        program = args.source.read_bytes()
        target = r"C:\VSSTUDIO\VSTUDIO.PRG"
    else:
        program = subprocess.check_output(["mtype", "-i", args.source, "::VSTUDIO.PRG"])
        target = r"A:\VSTUDIO.PRG"
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        (work / "reference.h").write_text(f"#define CHECK_PATH {json.dumps(target)}\n" + reference(program))
        def run(*cmd):
            subprocess.run(cmd, cwd=work, check=True)
        for source in (SDK / "crt0.S", ROOT / "diagnostics" / "loadcheck.c"):
            run("m68k-linux-gnu-gcc", "-m68000", "-mpcrel", "-Os", "-ffreestanding",
                "-fno-builtin", "-fcall-used-d2", "-fcall-used-a2", "-Wall", "-Wextra",
                "-Werror", "-I", work, "-c", source, "-o", source.stem + ".o")
        for base in (131072, 0):
            run("m68k-linux-gnu-ld", f"--defsym=_base={base}", "-T", SDK / "stimage.ld",
                "-o", "checker.elf", "crt0.o", "loadcheck.o")
            run("m68k-linux-gnu-objcopy", "-O", "binary", "checker.elf", f"{base}.bin")
        run("cmp", "0.bin", "131072.bin")
        run(sys.executable, SDK / "mkprg.py", "checker.elf", "0.bin", args.output.resolve())


if __name__ == "__main__":
    main()
