"""Add the 1040ST RAMHOLD boot workaround to a new copy of a diagnostic disk."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SDK = ROOT / "atari-runtime"


def build(source, output):
    with tempfile.TemporaryDirectory(dir=output.parent) as tmp:
        work = Path(tmp)
        disk = work / "disk.st"
        shutil.copyfile(source, disk)
        listing = subprocess.check_output(["mdir", "-b", "-i", disk, "::*"]).splitlines()
        if any(entry.upper().rstrip(b"/") == b"::/AUTO" for entry in listing):
            raise ValueError("Use an image without an AUTO folder so RAMHOLD runs first")

        def run(*cmd):
            subprocess.run(cmd, cwd=work, check=True)

        run("m68k-linux-gnu-gcc", "-m68000", "-c", ROOT / "diagnostics/ramhold.S", "-o", "guard.o")
        for base in (0x20000, 0):
            run("m68k-linux-gnu-ld", f"--defsym=_base={base}", "-T", SDK / "stimage.ld",
                "guard.o", "-o", "guard.elf")
            run("m68k-linux-gnu-objcopy", "-O", "binary", "guard.elf", f"{base}.bin")
        run("cmp", "0.bin", "131072.bin")
        run(sys.executable, SDK / "mkprg.py", "guard.elf", "0.bin", "RAMHOLD.PRG")
        run("mmd", "-i", disk, "::AUTO")
        run("mcopy", "-i", disk, "RAMHOLD.PRG", "::AUTO/RAMHOLD.PRG")
        run("mcopy", "-i", disk, "::AUTO/RAMHOLD.PRG", "readback.prg")
        run("cmp", "RAMHOLD.PRG", "readback.prg")
        os.link(disk, output)  # publish only a complete image, never replace one


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("disk", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.disk.resolve(), args.output.resolve())
