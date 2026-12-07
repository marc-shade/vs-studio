"""Run GEM and Studio through loopback TLS and the Hatari bench, directly or through a relay."""
import argparse
from contextlib import ExitStack, contextmanager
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


def server(stack, work, key, mbedtls):
    if mbedtls:
        from .build_firmware import check_wifi_tls
        check_wifi_tls(work, mbedtls.resolve())
        executable = work / "host/wifi_tls_gate"

        def firmware_peer(sock):
            fd = sock.fileno()
            subprocess.run([executable, str(fd), "0"], pass_fds=(fd,), input=key,
                           cwd=work/"C/VSCTRL", timeout=180, check=True)
        return firmware_peer

    ctx = server_context(key)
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

    return forward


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
    with ExitStack() as stack:
        forward = server(stack, work, key, args.pico_mbedtls)
        agent_env = dict(os.environ, ATARI_BENCH=str(args.bench))
        agent_env.pop("VS_STUDIO_WIFI_PSK", None)
        operator_env = dict(agent_env, VS_STUDIO_WIFI_PSK=key.hex())
        link = work / "link"
        journal = work / "relay.jsonl"
        if args.relay:
            host, port = stack.enter_context(peer(forward))
            relay = subprocess.Popen([sys.executable, emulator.HERE / "relay.py", "--wifi", f"{host}:{port}",
                                      "--directory", link, "--debug-log", journal, "--pico-stats"],
                                     env=operator_env)
            stack.callback(stop, relay)
            until(lambda: (link / "output").is_fifo() or relay.poll() is not None, "Wi-Fi relay startup", 8)
            assert relay.poll() is None

        @contextmanager
        def client_port():
            if args.relay:
                yield ["--link", link], agent_env
            else:
                with peer(forward) as (host, port):
                    yield ["--wifi", f"{host}:{port}"], operator_env

        def cli(script, *parts):
            with client_port() as (port_args, env):
                cmd = [sys.executable, emulator.HERE / script, *port_args, *map(str, parts)]
                result = subprocess.run(cmd, text=True, capture_output=True, timeout=45, env=env)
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
        if args.relay:
            relay.terminate()
            assert relay.wait(timeout=5) == 0 and not link.exists()
            records = journal.read_text()
            assert key.hex() not in records
            events = [json.loads(line) for line in records.splitlines()]
            assert sum(event["event"] == "connected" for event in events) == 1
            assert any(event["event"] == "reply" and event.get("channel") == "pico" for event in events)
            print("PASS one relay TLS session, PSK-free FIFO clients and Pico stats")
        print("PASS TLS-PSK GEM status and screen, launch, Studio page change and screen, return to GEM")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("rom", "bench", "accessory"):
        parser.add_argument("--"+name, type=Path, required=True)
    parser.add_argument("--disk", type=Path, default=emulator.HERE.parent/"VSCTRL.ST")
    parser.add_argument("--relay", action="store_true", help="exercise both clients through one Wi-Fi relay")
    parser.add_argument("--pico-mbedtls", type=Path, metavar="DIR",
                        help="build and run the firmware TLS server with the pinned Pico SDK's lib/mbedtls")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="vs-wifi-hatari-") as directory:
        run(args, Path(directory))
