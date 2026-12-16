"""Check a position-independent Atari executable without a relocation table."""
import argparse
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess

from PIL import Image

from ..gem_control import Desktop
from .gem_cycle import hatari_command
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for
from test_studio_hatari import stop


def build_program(path):
    # Exit with a distinctive code. Only immediate operands and GEMDOS, so
    # ABSFLAG is set and the file ends immediately after the trap.
    src = path.with_suffix(".S")
    src.write_text(".text\n\tmove.w #23,-(%sp)\n\tmove.w #0x4c,-(%sp)\n\ttrap #1\n")
    obj, raw = src.with_suffix(".o"), src.with_suffix(".bin")
    subprocess.run(["m68k-linux-gnu-as", "-m68000", src, "-o", obj], check=True)
    subprocess.run(["m68k-linux-gnu-objcopy", "-j", ".text", "-O", "binary", obj, raw], check=True)
    code = raw.read_bytes()
    with path.open("xb") as stream:
        stream.write(struct.pack(">H6IH", 0x601a, len(code), 0, 0, 0, 0, 0, 1) + code)


def program_exit(work, cartridge):
    trace = work / "gemdos.log"
    log = work / "hatari.log"

    def exited():
        errors = [line for line in log.read_text(errors="replace").splitlines()
                  if "Address Error" in line or "Bus Error" in line]
        if errors:
            raise RuntimeError(errors[0])
        if cartridge:
            stack = work / "pterm.bin"
            return stack.exists() and stack.read_bytes() == bytes.fromhex("004c0017")
        return trace.exists() and b"Pterm(23)" in trace.read_bytes()

    wait_for(exited, 45, "TOS did not observe the program's exit code")


def floppy(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    program = work / "XEXIT.PRG"
    build_program(program)
    disk = work / "auto.st"
    subprocess.run(["mformat", "-C", "-i", disk, "-f", "720", "::"], check=True)
    subprocess.run(["mmd", "-i", disk, "::AUTO"], check=True)
    subprocess.run(["mcopy", "-i", disk, program, "::AUTO/XEXIT.PRG"], check=True)
    cmd = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
           "--tos", args.tos, "--harddrive", "none", "--disk-a", disk, "--protect-floppy", "on",
           "--fast-forward", "on", "--confirm-quit", "off", "--sound", "off", "--trace", "gemdos",
           "--trace-file", work / "gemdos.log"]
    env = dict(os.environ, HOME=str(work), XDG_CONFIG_HOME=str(work / "config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    (work / "command.json").write_text(json.dumps(list(map(str, cmd))))
    with (work / "hatari.log").open("x") as log:
        guest = subprocess.Popen(cmd, env=env, cwd=work, stdout=log, stderr=subprocess.STDOUT)
        try:
            program_exit(work, False)
        finally:
            stop(guest)
    print("PASS TOS floppy loader observed Pterm(23)")


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"

    def install(root):
        folder = root / "VSSTUDIO"
        if sorted(p.name for p in folder.iterdir()) != ["CRASHVW.TOS", "VSTUDIO.PRG", "VSTUDIO.RSC"]:
            raise ValueError("expected three-file Studio folder")
        build_program(work / "XEXIT.PRG")
        shutil.copyfile(work / "XEXIT.PRG", folder / "XEXIT.PRG")

    with boot(args, install) as (master, tls, codec):
        usb, net = Desktop(master, codec), Desktop(tls, codec)
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as studio:
            root_text = root.crop((135, 119, 383, 128))
            name = studio.crop((355, 71, 422, 80))
        usb.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, root_text)
        usb.send([f"dclick {x+306} {y-17}"])
        frame, (x, y) = wait_for_picture(fifo, work, name)
        frame.save(work / "before.png")
        # --trace gemdos occupies the cartridge slot. Observe the trap and
        # its two stack words independently with the debugger instead.
        (work / "exit.ini").write_text('savebin pterm.bin "a7" #4\ncpureg\n')
        hatari_command(fifo, "hatari-debug b GemdosOpcode = $4c && OsCallParam = #23 :trace :once :file exit.ini")
        net.send([f"dclick {x+178} {y-17}"])
        program_exit(work, True)
        frame, _ = wait_for_picture(fifo, work, name)
        frame.save(work / "after.png")
        if usb.send(["crash"])[1]["crash"] != {"present": False}:
            raise ValueError("TOS has a saved exception")
    print("PASS GEMDRIVE loaded XEXIT.PRG, Pterm(23), GEM returned with no saved exception")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work",
                 "reference", "studio-reference"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--floppy", action="store_true", help="control boot in TOS with no cartridge")
    args = parser.parse_args()
    if args.floppy:
        floppy(args)
    else:
        run(args)
