"""Run a cold VDI or CRC comparison in a disposable Hatari guest.

Generates the existing checker's own debugger commands in a fresh directory,
captures all available drive pages and ST RAM, then runs the original checker.
No physical device, installed relay, external debugger script or card key is
used. The optional meter feed comes from the project's VS-1680 model.
"""
import argparse
from contextlib import ExitStack
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import socket
import subprocess
import sys
import time
import tty

from .check_idle_pattern import ACC, INF
from .check_redraw import require
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import prepare_flash
from .studio_midi import RecorderBench
from .test_supervision import wait_for
from test_studio_hatari import stop
from virtual_vs_midi import METER_TX, Recorder


class StartupMidi(RecorderBench):
    def __init__(self, work, sensing, meters):
        super().__init__(work)
        self.sensing, self.meters = sensing, meters

    def pump(self, wire, tx, capture, finished):
        buf = bytearray()
        model = Recorder(buf.extend)
        model.params[METER_TX] = int(self.meters)
        due = time.monotonic() + .3
        while not finished.wait(.005):
            model.feed(wire.read(8192))
            model.tick()
            if self.sensing and time.monotonic() >= due:
                buf.append(0xfe)
                due += .3
            if not buf:
                continue
            if len(buf) > 65536:
                raise RuntimeError("guest stopped accepting boot MIDI")
            try:
                sent = os.write(tx, buf)
            except BlockingIOError:
                continue
            require(sent and capture.write(buf[:sent]) == sent, "incomplete MIDI capture")
            del buf[:sent]

    def verify(self):
        data = self.recorder_out.read_bytes()
        if self.sensing:
            require(data.count(b"\xfe") >= 10, "no sustained Active Sensing input")
        if self.meters:
            messages = data.replace(b"\xfe", b"")
            # While the recorder is stopped, the model sends a 26-channel
            # meter sweep with silent levels and no clock or transport.
            sweep = b"".join(bytes([0xaf, n, 0]) for n in range(26))
            full, rest = divmod(len(messages), len(sweep))
            require(full >= 10 and messages == sweep * full + sweep[:rest], "invalid meter feed")
        elif self.sensing:
            require(data == b"\xfe" * len(data), "unexpected data on the sensing-only run")
        print("MIDI input bytes", len(data), "Active Sensing bytes", data.count(b"\xfe"))


def gate(args, path):
    """Choose the two existing prepare/check commands without interpreting log text."""
    common = ["--work", path, "--tos", args.tos, "--firmware", args.firmware,
              "--incident", args.incident]
    if args.vbl:
        module = "sidecart.linux.check_vbl_crc"
        options = ["--case", args.vbl]
        ini = path.with_name(path.name+"-start.ini")
    else:
        module = "sidecart.linux.check_vdi_return"
        options = ["--guest", args.guest, "--count", str(args.vdi)]
        if args.lower:
            options.append("--lower")
        if args.stack:
            options.append("--stack")
        ini = path.with_name(path.name+"-vdi")/"start.ini"
    cmd = [sys.executable, "-B", "-m", module, *common, *options]
    subprocess.run([*cmd, "--prepare"], check=True)
    require(ini.is_file(), "missing generated debugger script")
    return ini, [*cmd, "--check"]


def collect(args, work, ini):
    work.mkdir(mode=0o700)
    sd, home, flash = work/"sd", work/"home", work/"flash.bin"
    fifo = work/"hatari.fifo"
    home.mkdir()
    shutil.copytree(args.drive, sd/"hd")
    (sd/"floppies").mkdir()
    flash.write_bytes(prepare_flash(args.firmware, args.seed))
    with ExitStack() as stack:
        log = stack.enter_context((work/"hatari.log").open("x"))
        events = stack.enter_context((work/"events.jsonl").open("x", buffering=1))
        pages = stack.enter_context((work/"pages.jsonl").open("x", buffering=1))

        def record(event, **fields):
            events.write(json.dumps(dict(event=event, time=time.time(), **fields))+"\n")

        fd, slave = os.openpty()
        stack.callback(os.close, fd)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        # Private, ephemeral EmuMD key. No card or host key is consulted.
        token = sd/"VSNET.KEY"
        with os.fdopen(os.open(token, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as out:
            stack.callback(token.unlink)
            out.write(secrets.token_hex(32))
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]
        env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home/"config"),
                   SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy", VS_EMUMD_PTY=os.ttyname(slave))
        env.pop("VS_STUDIO_WIFI_PSK", None)
        env.pop("VS_STUDIO_WIFI_PSK_FILE", None)
        cmd = [args.hatari, "--machine", "st", "--memsize", "1", "--monitor", "rgb",
               "--tos", args.tos, "--harddrive", "none", "--disk-a", args.disk,
               "--protect-floppy", "on", "--sound", "off", "--borders", "off",
               "--statusbar", "off", "--drive-led", "off", "--aspect", "off", "--zoom", "1",
               "--confirm-quit", "off", "--cmd-fifo", fifo, "--md-sd", sd, "--md-firmware",
               args.firmware/"build/drives-emulator.mdfw", "--md-option", f"flash={flash}",
               "--md-option", f"wifi_forward=tcp:{port}:41680", "--parse", ini,
               "--trace", "xbios", "--trace-file", work/"trace.log"]
        midi = None
        if args.sensing or args.meters:
            midi = StartupMidi(work, args.sensing, args.meters)
            cmd.extend(midi.attach(stack))
        (work/"command.json").write_text(json.dumps(list(map(str, cmd)))+"\n")
        process = subprocess.Popen(cmd, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT)
        stack.callback(stop, process)
        deadline = time.monotonic() + args.seconds
        cursor, shot, connected = 0, 0, False

        def history(after):
            page = sample(fd, {"diag": 2, "after": after})
            pages.write(json.dumps(page, separators=(",", ":"))+"\n")
            require(not page["lost"] and page["through"] == after + len(page["calls"]),
                    "incomplete drive history")
            return page["through"]

        while time.monotonic() < deadline:
            time.sleep(3)
            require(process.poll() is None, "Hatari stopped during boot")
            shot += 1
            video_frame(fifo, work).save(work/f"shot-{shot:03d}.png")
            try:
                state = sample(fd, {"diag": 1})
            except TimeoutError as exc:
                if connected:
                    raise
                record("sample", shot=shot, error=repr(exc))
                continue
            # diag=1 has no request token. Repeated requests made while the
            # guest is starting can still be queued when the first is read.
            # Require a distinct history response before using the counter.
            # Echo both readings so the startup backlog remains auditable.
            if not connected:
                cursor = history(cursor)
                current = sample(fd, {"diag": 1})
                record("first_response", initial_ms=state["ms"], initial_seq=state["drive_seq"],
                       current_ms=current["ms"], current_seq=current["drive_seq"], through=cursor)
                state = current
                connected = True
            target = state["drive_seq"]
            require(target >= cursor, "drive call counter went backwards")
            while cursor < target:
                following = history(cursor)
                require(following > cursor, "history stopped before the sampled head")
                cursor = following
            record("sample", shot=shot, gem=state["gem"]["polls"], seq=target,
                   ms=state["ms"], through=cursor)
        require(connected and cursor > 0, "no drive telemetry")
        path = work/"ram.bin"
        hatari_command(fifo, "hatari-debug savebin ram.bin #0 #1048576")
        wait_for(lambda: path.exists() and path.stat().st_size == 1048576, 6, "missing ST memory")
        hatari_command(fifo, "hatari-debug quit")
        require(process.wait(timeout=8) == 0, "Hatari did not quit cleanly")
        record("end", through=cursor, shots=shot)
    if midi:
        midi.verify()


def run(args):
    require(sha256((args.drive/"GEMCTL.ACC").read_bytes()).hexdigest() == ACC and
            sha256((args.drive/"DESKTOP.INF").read_bytes()).hexdigest() == INF, "wrong boot layout")
    require(re.fullmatch(r"[/A-Za-z0-9._-]+", str(args.work)), "use a debugger-safe path")
    args.work.mkdir(mode=0o700, parents=True, exist_ok=False)
    d = args.work/"capture"
    ini, check = gate(args, d)
    collect(args, d, ini)
    subprocess.run(check, check=True)
    print("PASS capture, complete drive pages and original guest checks")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ("tos", "firmware", "seed", "disk", "drive", "incident", "hatari", "work"):
        cli.add_argument("--"+name, type=lambda s: Path(s).resolve(), required=True)
    group = cli.add_mutually_exclusive_group(required=True)
    group.add_argument("--vdi", type=int, choices=(0, 1, 8))
    group.add_argument("--vbl", choices=("base", "d0", "d14"))
    cli.add_argument("--guest", type=lambda s: Path(s).resolve())
    cli.add_argument("--stack", action="store_true")
    cli.add_argument("--lower", action="store_true")
    cli.add_argument("--meters", action="store_true")
    cli.add_argument("--sensing", action="store_true")
    cli.add_argument("--seconds", type=int, default=70)
    opt = cli.parse_args()
    if not 20 <= opt.seconds <= 600:
        cli.error("choose 20 to 600 seconds")
    if opt.vdi is not None and not opt.guest:
        cli.error("--vdi needs the matching --guest BOOT.BIN")
    if opt.vbl and (opt.stack or opt.lower or opt.guest or opt.meters or opt.sensing):
        cli.error("use the original Signal 6 guest without MIDI or VDI options for --vbl")
    run(opt)
