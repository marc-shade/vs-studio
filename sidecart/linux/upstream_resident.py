"""Run check_resident's unchanged guest and verifier on the official Drives plugin.

The plugin needs neither a virtual USB device nor a Wi-Fi listener. The only
generated disk tree belongs to this run. Use a seed created by emu_tests.py.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

from .check_resident import SIZE, generate, verify


def run(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    home = work / "home"
    home.mkdir()
    drive = work / "sd" / "hd"
    for directory in ("AUTO", "STUDIO2"):
        (drive / directory).mkdir(parents=True)
    files = generate(work, False, args.chain)
    for path in files:
        shutil.copyfile(path, drive / ("AUTO" if path.suffix == ".PRG" else "STUDIO2") / path.name)
    plugin = args.upstream / "build" / "drives-emulator.mdfw"
    flash = work / "flash.bin"
    settings = args.upstream / "tools" / "dev" / "md_settings.py"
    subprocess.run([sys.executable, "-IB", settings, args.seed, "-o", flash,
                    "GEMDRIVE_ENABLED=true", "GEMDRIVE_FOLDER=/hd", "GEMDRIVE_DRIVE=C",
                    "ACSI_ENABLED=false", "FLOPPY_ENABLED=false", "RTC_ENABLED=false"],
                   check=True, cwd=work)
    (work / "end.ini").write_text(f"savebin memory.bin $0 #{SIZE}\ncpureg\n")
    (work / "start.ini").write_text("b VBL = #9000 :once :trace :file end.ini\n")
    # Hatari's GEMDOS trace installs its own cartridge. Leave the slot
    # exclusively to the actual Drives firmware and use the RAM capture.
    argv = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
            "--tos", args.tos, "--harddrive", "none", "--sound", "off",
            "--confirm-quit", "off", "--fast-forward", "on", "--md-sd", work / "sd",
            "--md-firmware", plugin, "--md-option", f"flash={flash}",
            "--parse", "start.ini", "--run-vbls", "9100"]
    (work / "command.json").write_text(json.dumps(list(map(str, argv))))
    (work / "inputs.json").write_text(json.dumps({
        str(path): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in [args.tos, args.hatari, plugin, args.seed, settings, flash, *files]
    }, indent=2) + "\n")
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    with (work / "hatari.log").open("x") as log:
        subprocess.run(argv, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT,
                       timeout=200, check=True)
    shutil.copyfile(drive / "STUDIO2" / "LIFETIME.JSN", work / "LIFETIME.JSN")
    verify(work, args.chain)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--chain", action="store_true")
    for name in ("hatari", "tos", "upstream", "seed", "work"):
        parser.add_argument("--" + name, type=lambda p: Path(p).resolve(), required=True)
    run(parser.parse_args())
