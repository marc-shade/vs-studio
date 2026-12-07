"""Attach the production control dispatcher to a private Hatari GEMDOS drive."""
from pathlib import Path
import os
import pty
import subprocess
import tty

HERE = Path(__file__).resolve().parent


def prepare(folder):
    drive = folder / "C"
    mailbox = drive / "VSCTRL"
    mailbox.mkdir(parents=True)
    (drive / "REMOTE").mkdir()
    (mailbox / "READY.VS1").write_bytes(b"VS1\n")
    (drive / "DESKTOP.INF").write_bytes((HERE.parent / "DESKTOP.INF").read_bytes())
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                    HERE / "diagnostics.c", HERE / "bridge.c", HERE / "gem_bridge.c", HERE / "bench_bridge.c", "-o", folder / "bridge"], check=True)
    return ["--harddrive", str(drive), "--gemdos-drive", "C", "--alert-level", "fatal"]


def attach(folder, stack):
    master, slave = pty.openpty()
    stack.callback(os.close, master)
    stack.callback(os.close, slave)
    tty.setraw(slave)
    device = os.ttyname(slave)
    bridge = subprocess.Popen([folder / "bridge"], cwd=folder / "C/VSCTRL", stdin=master, stdout=master)
    def finish():
        bridge.terminate()
        bridge.wait(timeout=3)
    stack.callback(finish)
    return device
