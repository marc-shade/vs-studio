"""Execute Ptermres and normal and nested Pexec calls in an isolated Hatari TOS guest.

Use --floppy for native GEMDOS. Both branches require a new work directory.
The resident runs no code after Ptermres and installs no vectors.
"""
import argparse
import json
import os
from pathlib import Path
import struct
import subprocess
import sys

from .private_guest import boot
from .gem_cycle import hatari_command
from .test_supervision import wait_for

SIZE = 1024 * 1024
SIGN = b"STAY-4096-GEMDOS"


def generate(work, floppy, chain):
    sdk = Path(__file__).resolve().parents[2] / "atari-runtime"
    prefix = "A:\\" if floppy else "C:\\STUDIO2\\"
    src = Path(__file__).with_name("resident_probe.c").resolve()
    files = []

    def run(*cmd):
        subprocess.run(cmd, cwd=work, check=True)

    # The child stores a pointer to its basepage after a unique signature.
    # It keeps no handlers, so a faulty driver can safely overwrite it.
    for name, instructions in (
            ("LEAF", "move.w #23,-(%sp)\nmove.w #76,-(%sp)\ntrap #1"),
            ("ZERO", "clr.w -(%sp)\ntrap #1"),
            ("HOLD", "move.l 4(%sp),%a0\nlea self(%pc),%a1\nmove.l %a0,(%a1)\n"
             "move.w #39,-(%sp)\nmove.l #4096,-(%sp)\nmove.w #49,-(%sp)\ntrap #1\n"
             '.ascii "' + SIGN.decode() + '"\nself: .long 0')):
        (work / (name + ".S")).write_text(".text\n" + instructions + "\n")
        run("m68k-linux-gnu-as", "-m68000", name+".S", "-o", name+".o")
        run("m68k-linux-gnu-objcopy", "-O", "binary", "-j", ".text", name+".o", name+".text")
        code = (work / (name + ".text")).read_bytes()
        file = work / (name + ".BIN")
        file.write_bytes(struct.pack(">H6IH", 0x601a, len(code), 0, 0, 0, 0, 0, 0) + code + bytes(4))
        files.append(file)

    for name in ("NEST.BIN", "RUNSTAY.PRG"):
        flags = ["-DNEST"] if name == "NEST.BIN" else (["-DCHAIN"] if chain else [])
        for source in (sdk/"crt0.S", src):
            run("m68k-linux-gnu-gcc", "-m68000", "-mpcrel", "-Os", "-ffreestanding", "-fno-builtin",
                "-fcall-used-d2", "-fcall-used-a2", "-Wall", "-Wextra", "-Werror",
                "-DPREFIX=" + json.dumps(prefix), *flags, "-c", source, "-o", source.stem+".o")
        for base in (131072, 0):
            run("m68k-linux-gnu-ld", f"--defsym=_base={base}", "-T", sdk/"stimage.ld",
                "-o", name+".elf", "crt0.o", "resident_probe.o")
            run("m68k-linux-gnu-objcopy", "-O", "binary", name+".elf", f"{name}.{base}.bin")
        run("cmp", name+".0.bin", name+".131072.bin")
        run(sys.executable, sdk/"mkprg.py", name+".elf", name+".0.bin", name)
        files.append(work/name)
    return files


def bare(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    files = generate(work, True, args.chain)
    disk = work/"private.st"
    for cmd in (["mformat", "-C", "-i", disk, "-f", "720", "::"],
                ["mmd", "-i", disk, "::AUTO"],
                ["mcopy", "-i", disk, *files[:-1], "::"],
                ["mcopy", "-i", disk, files[-1], "::AUTO/RUNSTAY.PRG"]):
        subprocess.run(cmd, check=True)
    (work/"end.ini").write_text("savebin memory.bin $0 #1048576\ncpureg\n")
    (work/"start.ini").write_text("b VBL = #3700 :once :trace :file end.ini\n")
    argv = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
            "--tos", args.tos, "--harddrive", "none", "--disk-a", disk, "--protect-floppy", "off",
            "--fast-forward", "on", "--confirm-quit", "off", "--sound", "off", "--trace", "gemdos",
            "--trace-file", "gemdos.log", "--parse", "start.ini", "--run-vbls", "3900"]
    (work/"command.json").write_text(json.dumps(list(map(str, argv))))
    env = dict(os.environ, HOME=str(work), XDG_CONFIG_HOME=str(work/"config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    with (work/"hatari.log").open("x") as log:
        subprocess.run(argv, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT,
                       timeout=130, check=True)
    subprocess.run(["mcopy", "-i", disk, "::LIFETIME.JSN", work/"LIFETIME.JSN"], check=True)


def cartridge(args):
    def install(root):
        if root != args.work/"sd/hd" or root.is_symlink():
            raise ValueError("the guest must own its drive copy")
        if list((root/"AUTO").iterdir()) or list((root/"STUDIO2").iterdir()):
            raise ValueError("expected empty AUTO and STUDIO2 folders in the copy")
        for p in generate(args.work, False, args.chain):
            location = root / ("AUTO" if p.suffix == ".PRG" else "STUDIO2")
            with (location/p.name).open("xb") as out:
                out.write(p.read_bytes())

    work = args.work
    with boot(args, install):
        lifetime = work/"sd/hd/STUDIO2/LIFETIME.JSN"
        (work/"LIFETIME.JSN").write_bytes(lifetime.read_bytes())
        memory = work/"memory.bin"
        hatari_command(work/"hatari.fifo", "hatari-debug savebin memory.bin $0 #1048576")
        wait_for(lambda: memory.exists() and memory.stat().st_size == SIZE, 10, "no final RAM capture")


def verify(work, chain):
    raw = (work/"memory.bin").read_bytes()
    values = [int(v, 16) for v in json.loads((work/"LIFETIME.JSN").read_text())]
    results, free = values[1::2], values[::2]
    drops = [a-b for a, b in zip(free, free[1:])]
    code = (work/"HOLD.text").read_bytes()
    position = code.index(SIGN)
    blocks = []
    found = raw.find(SIGN)
    while found >= 0:
        bp = found-position-256
        if (bp >= 0 and bp+4096 <= len(raw) and
                raw[bp:bp+4] == (bp).to_bytes(4, "big") and
                raw[bp+8:bp+12] == (bp+256).to_bytes(4, "big") and
                raw[found+len(SIGN):found+len(SIGN)+4] == (bp).to_bytes(4, "big") and
                raw[bp+256:found] == code[:position]):
            blocks.append(bp)
        found = raw.find(SIGN, found + 1)
    summary = dict(results=results, free=free, drops=drops, resident=blocks,
                   saved_exception=raw[0x380:0x384].hex())
    (work/"summary.json").write_text(json.dumps(summary, indent=2)+"\n")
    print(json.dumps(summary))
    expected = [23, 0, 39, 23, 23, 23] + ([61, 0] if chain else [])
    if len(raw) != SIZE or results != expected or len(free) != len(expected)+1:
        raise ValueError("a child returned the wrong code or the probe failed to return")
    if len(blocks) != 1 or drops[2] < 4096 or not all(0 < n <= SIZE for n in free):
        raise ValueError("the resident TPA did not survive ordinary Pexec calls and GEM startup")
    if raw[0x380:0x384] == bytes.fromhex("12345678"):
        raise ValueError("TOS saved an exception")
    print("PASS Pterm, Pterm0, Ptermres, retained 4 KiB and subsequent child calls" +
          (", including nested Pexec" if chain else ""))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--floppy", action="store_true")
    parser.add_argument("--chain", action="store_true")
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work"):
        parser.add_argument("--"+name, type=lambda v: Path(v).resolve(), required=True)
    opts = parser.parse_args()
    (bare if opts.floppy else cartridge)(opts)
    verify(opts.work, opts.chain)
