"""Boot Drives with one AUTO program that only calls Pterm(0).

Build the plugin with tools/dev/mdfw.sh. Use the EmuMD edition of Hatari,
a TOS ROM and a seed from tools/dev/emu_tests.py. No USB or network needed.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys


def run(args):
    root = args.work
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    home = root / "home"
    home.mkdir()
    card = root / "sd"
    startup = card / "hd/AUTO"
    startup.mkdir(parents=True)
    # clr.w -(sp), move.w #$4c,-(sp), trap #1
    code = bytes.fromhex("4267 3f3c 004c 4e41")
    binary = struct.pack(">H6IH", 0x601a, len(code), 0, 0, 0, 0, 0, 0) + code + bytes(4)
    exe = startup / "EXIT.PRG"
    exe.write_bytes(binary)
    plugin = args.upstream / "build/drives-emulator.mdfw"
    settings = args.upstream / "tools/dev/md_settings.py"
    flash = root / "flash.bin"
    subprocess.run([sys.executable, "-IB", settings, args.seed, "-o", flash,
                    "GEMDRIVE_ENABLED=true", "GEMDRIVE_FOLDER=/hd", "GEMDRIVE_DRIVE=C",
                    "ACSI_ENABLED=false", "FLOPPY_ENABLED=false", "RTC_ENABLED=false"],
                   cwd=root, check=True)
    # GEMDOS/AES trace options would put Hatari's own ROM in the slot.
    (root / "entry.ini").write_text("cpureg\nsavebin entry.bin #0 #1048576\n")
    (root / "end.ini").write_text("savebin final.bin #0 #1048576\ncpureg\n")
    (root / "start.ini").write_text(
        "b pc < $f8000 && (pc).l = $42673f3c :once :trace :file entry.ini\n"
        "b VBL = #9000 :once :trace :file end.ini\n")
    command = list(map(str, [
        args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
        "--tos", args.tos, "--harddrive", "none", "--sound", "off", "--confirm-quit", "off",
        "--fast-forward", "on", "--md-sd", card, "--md-firmware", plugin,
        "--md-option", f"flash={flash}", "--parse", "start.ini", "--run-vbls", 9100]))
    inputs = {f.name: hashlib.sha256(f.read_bytes()).hexdigest()
              for f in (args.tos, args.hatari, args.seed, plugin, settings, exe)}
    (root / "setup.json").write_text(json.dumps(dict(command=command, inputs=inputs), indent=2))
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home/"config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy")
    logfile = root / "hatari.log"
    with logfile.open("x") as log:
        subprocess.run(command, env=env, cwd=root, stdout=log, stderr=subprocess.STDOUT,
                       timeout=200, check=True)
    text = logfile.read_text(errors="replace")
    match = re.search(r"^([0-9a-fA-F]{8}) 4267\s+", text, re.M)
    if not match:
        raise ValueError("no trace of the AUTO entry")
    pc = int(match[1], 16)
    initial = (root / "entry.bin").read_bytes()
    final = (root / "final.bin").read_bytes()
    if len(initial) != 1048576 or len(final) != len(initial) or initial[pc:pc+8] != code:
        raise ValueError("wrong executed program or incomplete memory capture")
    if initial[0x380:0x384] != bytes(4):
        raise ValueError("an exception preceded Pterm")
    if exe.read_bytes() != binary:
        raise ValueError("the guest program changed")
    result = dict(entry=hex(pc), initial="clear", final=final[0x380:0x384].hex())
    if final[0x380:0x384] == bytes.fromhex("12345678"):
        vector = final[0x3c4]
        frame = 0x380 + (86 if vector in (2, 3) else 78)
        result.update(vector=vector, saved_pc=hex(struct.unpack_from(">I", final, frame)[0]))
    (root / "result.json").write_text(json.dumps(result, indent=2))
    print(json.dumps(result), flush=True)
    if final[0x380:0x384] != bytes(4):
        raise ValueError("new TOS exception after Pterm(0)")
    print("PASS exact eight-byte AUTO program entered and no saved exception after exit")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("work", "hatari", "tos", "upstream", "seed"):
        parser.add_argument("--"+flag, required=True, type=lambda s: Path(s).resolve())
    run(parser.parse_args())
