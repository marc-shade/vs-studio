"""Run both --wifi CLIs through a loopback TLS peer and the Hatari cartridge bench."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import secrets
import select
import shutil
import subprocess
import sys
import tempfile

from test_studio_hatari import stop, until
from . import emulator
from .control import save_screen
from .ports import connection
from .test_wifi import peer, server_context


def run(args, work):
    options = emulator.prepare(work)
    disk = work / "studio.st"
    shutil.copyfile(args.disk, disk)
    shutil.copyfile(args.accessory, work / "C/GEMCTL.ACC")
    listing = subprocess.check_output(["mdir", "-b", "-i", disk, "::*"], text=True).splitlines()
    icons = sorted(listing, key=lambda name: (not name.endswith("/"), name.upper()))
    row, col = divmod(icons.index("::/VSTUDIO.PRG"), 8)

    sys.path.insert(0, str(args.bench.resolve() / "scripts"))
    import stprobe

    key = secrets.token_bytes(32)
    ctx = server_context(key)
    with ExitStack() as stack:
        device = emulator.attach(work, stack)
        fd = stack.enter_context(connection(device))

        def forward(sock):
            with ctx.wrap_socket(sock, server_side=True) as tls:
                while True:
                    ready, _, _ = select.select([tls, fd], [], [], 5)
                    if not ready:
                        raise TimeoutError("idle TLS bench connection")
                    if tls in ready:
                        data = tls.recv(16384)
                        if not data:
                            return
                        if os.write(fd, data) != len(data):
                            raise OSError("short bench write")
                    if fd in ready:
                        data = os.read(fd, 640)
                        if not data:
                            raise ConnectionError("bench dispatcher disconnected")
                        tls.sendall(data)

        def cli(script, *parts):
            with peer(forward) as (host, port):
                cmd = [sys.executable, emulator.HERE / script, "--wifi", f"{host}:{port}", *map(str, parts)]
                result = subprocess.run(cmd, text=True, capture_output=True, timeout=45,
                                        env=dict(os.environ, VS_STUDIO_WIFI_PSK=key.hex(), ATARI_BENCH=str(args.bench)))
                if result.returncode:
                    raise RuntimeError(f"{script} {parts}: {result.stderr}")
                return json.loads(result.stdout)

        trace = work / "trace.log"
        log = stack.enter_context((work / "hatari.log").open("w"))
        guest = subprocess.Popen(["hatari", "--machine", "st", "--memsize", "1", "--monitor", "rgb",
                                  "--tos", args.rom.resolve(), "--disk-a", disk, "--sound", "off",
                                  "--fast-forward", "on", "--confirm-quit", "off", "--trace", "gemdos",
                                  "--trace-file", trace, *options], cwd=work, stdout=log, stderr=log,
                                 env=dict(os.environ, SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy"))
        stack.callback(stop, guest)
        until(lambda: trace.exists() and r'Fopen("C:\REMOTE\CMD.TXT' in trace.read_text(errors="replace"),
              "GEM accessory did not poll", 30)
        assert cli("gem_control.py", "status")["rez"] == 1
        assert cli("gem_control.py", "screen", work / "gem.png")["ok"]
        capture = (work / "C/REMOTE/SCREEN.PI").read_bytes()
        assert (work / "gem.png").read_bytes() == stprobe.degas_to_png(capture, native=True)
        state = cli("gem_control.py", "launch-studio", min(592, 104+72*col), 52+40*row)
        assert state["studio"]["page"] == "Tracks"
        assert cli("control.py", "arrange")["page"] == "Arrange"
        shot = cli("control.py", "screen", work / "studio.png")
        frame = (work / "C/VSCTRL/FRAME.BIN").read_bytes()
        assert shot["page"] == "Arrange" and frame[:16].decode("ascii") == shot["id"]
        save_screen(frame[16:], work / "guest.png")
        assert (work / "studio.png").read_bytes() == (work / "guest.png").read_bytes()
        assert cli("control.py", "state")["page"] == "Arrange"
        state = cli("control.py", "key", "q")
        if state["prompt"] == "exit":
            cli("control.py", "key", "y")
        assert cli("gem_control.py", "status")["ok"]
        print("PASS TLS-PSK GEM status and screen, launch, Studio page change and screen, return to GEM")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("rom", "bench", "accessory"):
        parser.add_argument("--"+name, type=Path, required=True)
    parser.add_argument("--disk", type=Path, default=emulator.HERE.parent/"VSCTRL.ST")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="vs-wifi-hatari-") as directory:
        run(args, Path(directory))
