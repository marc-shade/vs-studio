"""Build the text remote and format a fresh 720 KiB Atari disk."""
from pathlib import Path
import os
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parent
def run(*args, **options):
    return subprocess.run(args, check=True, **options)

def build_base(w):
    atari = root / "atari-runtime"
    crt = w / "crt0.o"
    run("m68k-linux-gnu-gcc", "-m68000", "-c", atari / "crt0.S", "-o", crt)
    objects = [crt]
    for name in ("identity", "check", "remote_io"):
        obj = w / (name + ".o")
        run("m68k-linux-gnu-gcc", "-m68000", "-DTEXT_REMOTE", "-c", root / (name + ".S"), "-o", obj)
        if name != "remote_io":
            run("m68k-linux-gnu-objcopy", "--redefine-sym", "main=" + name + "_main", obj)
        objects.append(obj)
    obj = w / "remote.o"
    run("m68k-linux-gnu-gcc", "-m68000", "-mpcrel", "-Os", "-ffreestanding",
        "-fno-builtin", "-fcall-used-d2", "-fcall-used-a2", "-Wall", "-Wextra",
        "-Werror", "-c", root / "remote.c", "-o", obj)
    objects.append(obj)
    elf = w / "program.elf"
    for base in (131072, 0):
        run("m68k-linux-gnu-ld", "--defsym", f"_base={base}", "-T", atari / "stimage.ld",
            "-o", elf, *objects)
        run("m68k-linux-gnu-objcopy", "-O", "binary", elf, w / f"{base}.bin")
    run("cmp", w / "0.bin", w / "131072.bin")
    remote = w / "VSREMOTE.TOS"
    run(sys.executable, atari / "mkprg.py", elf, w / "0.bin", remote)
    image = w / "ROLAND.ST"
    run("mformat", "-C", "-i", image, "-t", "80", "-h", "2", "-s", "9", "-v", "ROLANDVS", "::")
    run("mcopy", "-i", image, remote, "::VSREMOTE.TOS")
    run("mcopy", "-t", "-i", image, root / "START.TXT", "::START.TXT")
    run("mcopy", "-i", image, root / "DESKTOP.INF", "::DESKTOP.INF")
    copied = run("mtype", "-i", image, "::VSREMOTE.TOS", capture_output=True).stdout
    if copied != remote.read_bytes():
        raise ValueError("remote differs in image")
    return image


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        os.replace(build_base(Path(tmp)), root / "ROLAND.ST")
