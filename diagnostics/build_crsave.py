"""Build the TOS 1.x crash-record archiver into a new private recovery floppy image."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from diagnostics.build_ramhold import ROOT, SDK


def build(source, dest):
    with tempfile.TemporaryDirectory(dir=dest.parent) as folder:
        work = Path(folder)
        def run(*args):
            subprocess.run(args, cwd=work, check=True)
        for path in (SDK / "crt0.S", ROOT / "diagnostics/crsave.c"):
            run("m68k-linux-gnu-gcc", "-m68000", "-mpcrel", "-Os", "-ffreestanding",
                "-fno-builtin", "-fcall-used-d2", "-fcall-used-a2", "-Wall", "-Wextra",
                "-Werror", "-c", path, "-o", path.stem + ".o")
        for base in (131072, 0):
            run("m68k-linux-gnu-ld", f"--defsym=_base={base}", "-T", SDK / "stimage.ld",
                "-o", "reader.elf", "crt0.o", "crsave.o")
            run("m68k-linux-gnu-objcopy", "-O", "binary", "reader.elf", f"{base}.bin")
        run("cmp", "0.bin", "131072.bin")
        run(sys.executable, SDK / "mkprg.py", "reader.elf", "0.bin", "CRSAVE.PRG")
        disk = work / "boot.st"
        shutil.copyfile(source, disk)
        run("mmd", "-i", disk, "::AUTO")
        run("mcopy", "-i", disk, "CRSAVE.PRG", "::AUTO/CRSAVE.PRG")
        run("mcopy", "-i", disk, "::AUTO/CRSAVE.PRG", "readback.prg")
        run("cmp", "CRSAVE.PRG", "readback.prg")
        os.link(disk, dest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="TOS floppy image without an AUTO folder")
    parser.add_argument("output", type=Path, help="new image")
    opts = parser.parse_args()
    build(opts.source.resolve(), opts.output.resolve())
