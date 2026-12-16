"""Test absolute and relocatable Pexec(3) loads after an ordinary data-bearing program."""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

from PIL import Image

from ..gem_control import Desktop
from .gem_cycle import hatari_command
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for
from test_studio_hatari import stop


def build(work, floppy):
    """Three non-executed files have the same text and different loader requirements."""
    sdk = Path(__file__).resolve().parents[2] / "atari-runtime"
    prefix = "A:\\" if floppy else "C:\\VSSTUDIO\\"
    code = bytes.fromhex("203c 00000010 4e75")
    files = []
    for name, data, absolute, reloc in (
            ("YDATA", struct.pack(">II", 2, 0), 0, bytes(4)),
            ("ZABS", b"", 1, b""),
            ("ZREL", b"", 0, bytes.fromhex("00000002 00"))):
        file = work / (name + ".PRG")
        with file.open("xb") as f:
            f.write(struct.pack(">H6IH", 0x601a, len(code), len(data), 0, 0, 0, 0, absolute))
            f.write(code + data + reloc)
        files.append(file)
    free = work / "free.S"
    free.write_text(".text\n.globl free_block\nfree_block:\n"
                    " move.l 4(%sp),-(%sp)\n move.w #0x49,-(%sp)\n"
                    " trap #1\n addq.l #6,%sp\n rts\n")

    def run(*cmd):
        subprocess.run(cmd, cwd=work, check=True)

    for src in (sdk / "crt0.S", free, Path(__file__).with_name("pexec_probe.c").resolve()):
        run("m68k-linux-gnu-gcc", "-m68000", "-mpcrel", "-Os", "-ffreestanding",
            "-fno-builtin", "-fcall-used-d2", "-fcall-used-a2", "-Wall", "-Wextra",
            "-Werror", "-DPREFIX=" + json.dumps(prefix), "-c", src, "-o", src.stem+".o")
    for base in (131072, 0):
        run("m68k-linux-gnu-ld", f"--defsym=_base={base}", "-T", sdk/"stimage.ld",
            "-o", "pair.elf", "crt0.o", "free.o", "pexec_probe.o")
        run("m68k-linux-gnu-objcopy", "-O", "binary", "pair.elf", f"{base}.bin")
    run("cmp", "0.bin", "131072.bin")
    run(sys.executable, sdk/"mkprg.py", "pair.elf", "0.bin", "XPAIR.PRG")
    return files


def floppy(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    files = build(work, True)
    disk = work/"auto.st"
    for command in (["mformat", "-C", "-i", disk, "-f", "720", "::"],
                    ["mmd", "-i", disk, "::AUTO"],
                    ["mcopy", "-i", disk, *files, "::"],
                    ["mcopy", "-i", disk, work/"XPAIR.PRG", "::AUTO/XPAIR.PRG"]):
        subprocess.run(command, check=True)
    trace = work / "gemdos.log"
    argv = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
            "--tos", args.tos, "--harddrive", "none", "--disk-a", disk, "--protect-floppy", "on",
            "--fast-forward", "on", "--confirm-quit", "off", "--sound", "off", "--trace", "gemdos",
            "--trace-file", trace]
    env = dict(os.environ, HOME=str(work), XDG_CONFIG_HOME=str(work/"config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    (work/"command.json").write_text(json.dumps(list(map(str, argv))))
    with (work/"hatari.log").open("x") as log:
        guest = subprocess.Popen(argv, env=env, cwd=work, stdout=log, stderr=subprocess.STDOUT)
        try:
            def finished():
                if guest.poll() is not None:
                    raise RuntimeError(f"Hatari exited {guest.returncode}")
                if trace.exists():
                    return re.search(r"Pterm\((\d+)\)", trace.read_text(errors="replace"))
                return None
            result = wait_for(finished, 40, "no Pterm from control disk")
            if result.group(1) != "23":
                raise ValueError("floppy Pterm: "+result.group(1))
        finally:
            stop(guest)
    print("PASS bare TOS Pexec(3), Pterm(23), absolute and relocatable values")


def cartridge(args):
    work = args.work
    fifo = work/"hatari.fifo"

    def install(root):
        folder = root / "VSSTUDIO"
        if sorted(p.name for p in folder.iterdir()) != ["CRASHVW.TOS", "VSTUDIO.PRG", "VSTUDIO.RSC"]:
            raise ValueError("expected the three-file Studio folder")
        for file in [*build(work, False), work/"XPAIR.PRG"]:
            shutil.copyfile(file, folder/file.name)

    with boot(args, install) as (master, net, codec):
        desk = Desktop(master, codec)
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as studio:
            folder = root.crop((135, 119, 383, 128))
            name = studio.crop((355, 71, 422, 80))
        desk.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, folder)
        desk.send([f"dclick {x+306} {y-17}"])
        frame, (x, y) = wait_for_picture(fifo, work, name)
        frame.save(work/"before.png")
        (work/"exit.ini").write_text('savebin stack.bin "a7" #4\nsavebin memory.bin $0 $60000\ncpureg\n')
        hatari_command(fifo, "hatari-debug b GemdosOpcode = $4c :trace :once :file exit.ini")
        Desktop(net, codec).send([f"dclick {x+178} {y-17}"])
        snap = work / "memory.bin"
        wait_for(lambda: snap.is_file() and snap.stat().st_size == 0x60000, 30, "no GEMDOS Pterm")
        stack = (work/"stack.bin").read_bytes()
        trap, status = struct.unpack(">HH", stack)
        ram = snap.read_bytes()
        rows = [struct.unpack_from(">7I", ram, m.end()) for m in re.finditer(b"ABSP", ram[:-28])]
        rows = [row for row in rows if row[-1] == status]
        print("Pterm", status, "observations", [[hex(n) for n in row] for row in rows])
        if trap != 0x4c or len(rows) != 1:
            raise ValueError(f"invalid measurement {stack.hex()}")
        first, second, third, prior, absolute, relative, code = rows[0]
        (work/"observation.json").write_text(json.dumps(dict(text=rows[0][:3], original=prior,
            absolute=absolute, relative=relative, exit=code))+"\n")
        wait_for_picture(fifo, work, name)
        if desk.send(["crash"])[1]["crash"] != {"present": False}:
            raise ValueError("saved exception after Pexec")
        if not (first == second and first > 0 and third > 0 and prior == absolute == 16
                and relative == third + 16 and code == 23):
            raise ValueError(f"unexpected Pexec results, Pterm({code})")
    print("PASS same address, absolute $10 unchanged, relocatable TEXT+$10, Pterm(23)")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work",
                 "reference", "studio-reference"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--floppy", action="store_true")
    opts = parser.parse_args()
    (floppy if opts.floppy else cartridge)(opts)
