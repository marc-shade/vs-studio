"""Start an isolated ST with a private copy of the drive and both control links."""
from contextlib import ExitStack, contextmanager
import json
import os
import secrets
import shutil
import socket
import subprocess
import sys
import tty

from ..wifi import wifi_connection
from .gem_cycle import sample
from .network_cycle import prepare_flash
from .test_supervision import wait_for
from test_studio_hatari import stop


@contextmanager
def boot(args, prepare):
    sys.path.insert(0, str(args.bench / "scripts"))
    import remote

    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    sd = work / "sd"
    root = sd / "hd"
    shutil.copytree(args.drive, root)
    prepare(root)
    (sd / "floppies").mkdir()
    flash = work / "flash.bin"
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    home = work / "home"
    home.mkdir()
    with ExitStack() as stack:
        master, slave = os.openpty()
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", VS_EMUMD_PTY=os.ttyname(slave))
        env.pop("VS_STUDIO_WIFI_PSK", None)
        env.pop("VS_STUDIO_WIFI_PSK_FILE", None)
        card_key = sd / "VSNET.KEY"
        with os.fdopen(os.open(card_key, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as stream:
            stack.callback(card_key.unlink)
            original = os.environ.get("VS_STUDIO_WIFI_PSK")
            if original is None:
                stack.callback(os.environ.pop, "VS_STUDIO_WIFI_PSK", None)
            else:
                stack.callback(os.environ.__setitem__, "VS_STUDIO_WIFI_PSK", original)
            os.environ["VS_STUDIO_WIFI_PSK"] = secrets.token_hex(32)
            stream.write(os.environ["VS_STUDIO_WIFI_PSK"])
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            endpoint = sock.getsockname()
        log = stack.enter_context((work / "hatari.log").open("x"))
        cmd = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
               "--tos", args.tos, "--harddrive", "none", "--disk-a", args.disk,
               "--protect-floppy", "on", "--sound", "off", "--borders", "off",
               "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
               "--confirm-quit", "off", "--md-sd", sd, "--md-firmware",
               args.firmware / "build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
               "--md-option", f"wifi_forward=tcp:{endpoint[1]}:41680", "--cmd-fifo", work / "hatari.fifo"]
        (work / "command.json").write_text(json.dumps(list(map(str, cmd))))
        guest = subprocess.Popen(cmd, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, guest)

        def ready():
            if guest.poll() is not None:
                raise RuntimeError(f"Hatari exited {guest.returncode}")
            if not (root / "VSCTRL/READY.VS1").is_file():
                return False
            try:
                return sample(master, {"diag": 1})["gem"]["polls"]["opens"] >= 3
            except TimeoutError:
                return False

        wait_for(ready, 110, "GEM did not start polling")
        with wifi_connection(endpoint) as tls:
            yield master, tls, remote
