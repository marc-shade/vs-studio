"""Exercise both USB command channels from a cold TOS desktop on a private test disk."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

from . import emulator

ROOT = Path(__file__).resolve().parents[1]


def run(args):
    work = args.work.resolve()
    work.mkdir()
    options = emulator.prepare(work)
    shutil.copyfile(args.accessory, work / "C/GEMCTL.ACC")
    disk = work / "studio.st"
    shutil.copyfile(args.disk, disk)
    listing = subprocess.check_output(["mdir", "-b", "-i", disk, "::*"], text=True).splitlines()
    icons = sorted(listing, key=lambda name: (not name.endswith("/"), name.upper()))
    row, col = divmod(icons.index("::/VSTUDIO.PRG"), 8)

    def cli(script, *params):
        result = subprocess.run([sys.executable, script, *port, *map(str,params)],
                                capture_output=True, text=True, timeout=45)
        if result.returncode:
            raise RuntimeError(f"{script.name} {params}: {result.stdout} {result.stderr}")
        return json.loads(result.stdout)

    def desktop(*params):
        return cli(ROOT/"sidecart/gem_control.py", "--bench", args.bench, *params)

    def studio(*params):
        return cli(ROOT / "sidecart/control.py", *params)

    with ExitStack() as stack:
        device = emulator.attach(work, stack)
        port=["--tty",device]
        if args.relay:
            endpoint=work/"endpoint"
            relay=subprocess.Popen([sys.executable,ROOT/"sidecart/relay.py","--tty",device,"--directory",endpoint])
            def close_relay():
                relay.terminate()
                relay.wait(timeout=5)
            stack.callback(close_relay)
            deadline=time.monotonic()+3
            while not (endpoint/"output").exists():
                if relay.poll() is not None or time.monotonic()>=deadline:
                    raise RuntimeError("relay startup failed")
                time.sleep(.02)
            port=["--link",endpoint]
        log = stack.enter_context((work / "hatari.log").open("w"))
        hatari = subprocess.Popen(["hatari","--machine","st","--memsize","1","--monitor","rgb",
                                   "--tos",args.rom.resolve(),"--disk-a",disk,"--sound","off",
                                   "--fast-forward","on","--confirm-quit","off",
                                   "--trace","gemdos","--trace-file",work/"trace.log",*options],
                                  cwd=work,stdout=log,stderr=log,
                                  env=dict(os.environ,SDL_VIDEODRIVER="dummy",SDL_AUDIODRIVER="dummy"))
        def finish():
            hatari.terminate()
            hatari.wait(timeout=5)
        stack.callback(finish)
        # A command already present at accessory startup is intentionally ignored.
        def wait_trace(pattern, description):
            trace=work/"trace.log"
            deadline=time.monotonic()+30
            while time.monotonic()<deadline and hatari.poll() is None:
                if trace.exists() and re.search(pattern,trace.read_text(errors="replace")):
                    return
                time.sleep(.1)
            raise RuntimeError(description)

        wait_trace(r'Fopen\("C:\\REMOTE\\CMD\.TXT', "GEM accessory did not poll on C")
        time.sleep(.25)
        state=desktop("status")
        assert state["rez"]==1 and state["version"]["inject"] in ("ring","rom"), state
        print("guest accessory",state,flush=True)
        desktop("screen",work/"before.png")
        state=desktop("move",37,61)
        assert (state["x"],state["y"])==(37,61),state
        state=desktop("tap","01")
        assert state["ok"],state
        desktop("screen",work/"after-move.png")
        assert (work/"before.png").read_bytes()!=(work/"after-move.png").read_bytes()
        state=desktop("launch-studio",min(592,104+72*col),52+40*row)
        assert state["studio"]["page"]=="Tracks", state
        print("double-click",state,flush=True)
        wait_trace(r'Pexec\(0, "(?:A:\\)?VSTUDIO\.PRG"', "GEM did not execute Studio")
        wait_trace(r'Fopen\("C:\\VSCTRL\\REQUEST\.JSN', "Studio did not initialize its own mailbox")
        assert studio("state")["page"]=="Tracks"
        assert studio("arrange")["page"]=="Arrange"
        assert studio("tracks")["page"]=="Tracks"
        print("GEM launched VSTUDIO.PRG, Studio answered Tracks / Arrange / Tracks",flush=True)
        # Exit through the app and confirm the same accessory resumes on the desktop.
        state=studio("key","q")
        if state["prompt"]=="exit":
            studio("key","y")
        wait_trace(r'Pterm\(0\)', "Studio did not exit")
        assert desktop("status")["ok"]
        desktop("screen",work/"returned.png")
        print("PASS GEM mouse, keyboard, screen, launch, Studio control, exit and GEM reacquisition")


if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    for name in ("rom","accessory","bench","work"):
        ap.add_argument("--"+name,type=Path,required=True)
    ap.add_argument("--disk",type=Path,default=ROOT/"VSCTRL.ST")
    ap.add_argument("--relay", action="store_true", help="test the agent FIFO route")
    run(ap.parse_args())
