"""Build the native VS Studio PRG and package it on a standalone 720 KiB Atari disk."""
from build_disk import build_base
from fx_catalog import build_resource
from studio_prg import add_relocations
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

root = Path(__file__).resolve().parent
sdk = root / "atari-runtime"

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--mixer-trace", action="store_true", help="produce the instrumented MIXTRACE.ST disk")
parser.add_argument("--phase-probe", type=Path, metavar="PRG",
                    help="write a separate diagnostic PRG with live screen markers")
parser.add_argument("--sidecart-control", choices=list("CDEFGHIJKLMNOP"), metavar="DRIVE",
                    help="build VSCTRL.ST for the selected GEMDRIVE letter")
args = parser.parse_args()
trace = args.mixer_trace
if trace and args.sidecart_control:
    parser.error("choose one disk profile")
if args.phase_probe and (trace or not args.sidecart_control or args.phase_probe.exists()):
    parser.error("--phase-probe needs --sidecart-control, a new output path, and no mixer trace")

def run(*args):
    subprocess.run(args, check=True)

with tempfile.TemporaryDirectory(dir=root) as directory:
    work = Path(directory)
    objects = []
    sources = [sdk / "crt0.S", root / "studio_platform.S", root / "identity.S",
                root / "check.S", root / "remote_io.S", root / "studio_song.c",
                root / "studio_engine.c", root / "studio_identity.c", root / "studio_sysex.c", root / "studio_screen.c", root / "studio_fx.c", root / "studio_console.c", root / "studio_takes.c", root / "studio_audio.c", root / "studio_routing.c", root / "studio_joystick.c", root / "studio_ui.c"]
    if args.sidecart_control:
        sources.append(root / "studio_control.c")
    if trace:
        sources.append(root / "studio_mixtrace.c")
    for src in sources:
        obj = work / (src.stem + ".o")
        run("m68k-linux-gnu-gcc", "-Os", "-m68000", "-fno-pic", "-fno-pie", "-ffreestanding",
            "-fno-builtin", "-fcall-used-d2", "-fcall-used-a2", "-fno-jump-tables",
            "-fno-store-merging",  # GCC can merge byte stores at odd offsets on 68000.
            *([f'-DVS_CONTROL_DRIVE="{args.sidecart_control}"'] if args.sidecart_control else []),
            *(["-DSTUDIO_PHASE_PROBE"] if args.phase_probe else []),
            *(["-DMIX_TRACE"] if trace else []), "-I", sdk, "-Wall", "-Wextra", "-Werror", "-c", src, "-o", obj)
        if src.stem in ("identity","check"):
            run("m68k-linux-gnu-objcopy", "--redefine-sym", "main="+src.stem+"_main", obj)
        objects.append(obj)
    elf = work / "studio.elf"
    for base in (131072,0):
        run("m68k-linux-gnu-ld", "--emit-relocs", "--defsym", f"_base={base}", "-T", root / "studio.ld",
            "-o", elf, *objects)
        run("m68k-linux-gnu-objcopy", "-O", "binary", elf, work / f"{base}.bin")
    prg=work/"VSTUDIO.PRG"
    run(sys.executable,sdk/"mkprg.py",elf,work/"0.bin",prg)
    add_relocations(prg,elf,(work/"131072.bin").read_bytes(),131072)
    if args.phase_probe:
        with args.phase_probe.open("xb") as output:
            output.write(prg.read_bytes())
        raise SystemExit(0)
    image = build_base(work)
    run("mcopy","-i",image,prg,"::VSTUDIO.PRG")
    (work/"VSTUDIO.RSC").write_bytes(build_resource())
    run("mcopy","-i",image,work/"VSTUDIO.RSC","::VSTUDIO.RSC")
    run("mcopy","-t","-i",image,root/"STUDIO.TXT","::STUDIO.TXT")
    run("mcopy","-i",image,"::VSTUDIO.PRG",work/"verify.prg")
    run("cmp",prg,work/"verify.prg")
    if trace:
        (root/"MIXTRACE.SYM").write_bytes(subprocess.check_output(["m68k-linux-gnu-nm","-n",elf]))
        os.replace(image,root/"MIXTRACE.ST")
    elif args.sidecart_control:
        os.replace(image,root/"VSCTRL.ST")
    else:
        os.replace(prg,root/prg.name)
        os.replace(image,root/"VSTUDIO.ST")

