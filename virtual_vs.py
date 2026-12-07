#!/usr/bin/python3
"""Launch Hatari with the virtual VS-1680 on private, bidirectional MIDI pipes."""

import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import tkinter as tk
import wave
from contextlib import ExitStack
from pathlib import Path
from tkinter import ttk

from virtual_vs_midi import Recorder, STATUS, STATUS_NAMES, TAKE, LEVEL, PAN, METER_TX, timecode

ROOT = Path(__file__).resolve().parent
BG, FIELD, INK, DIM = "#151b1d", "#222c2e", "#eef3e9", "#adbbb6"
TEAL, AMBER = "#75dec0", "#ffc47d"
MONO = "DejaVu Sans Mono"


def arguments():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument(
        "--rom", type=Path, required=True, help="your Atari TOS ROM image"
    )
    p.add_argument("--disk", type=Path, default=ROOT / "VSTUDIO.ST")
    p.add_argument("--run-dir", type=Path, help="empty directory for floppy copy, log and state")
    p.add_argument("--device", type=int, choices=range(1, 33), default=17, metavar="1..32")
    p.add_argument("--sidecart-control", action="store_true",
                   help="attach a local control tty to the VSCTRL.ST guest (GEMDRIVE C)")
    p.add_argument("--sync", choices=["Clock", "MTC"], default="Clock")
    p.add_argument("--startgem", type=Path, help="boot C:\\VSSTUDIO using your STARTGEM.PRG")
    p.add_argument("--song-name", default="Song 001", help="name of this virtual recorder song")
    audio = p.add_mutually_exclusive_group()
    audio.add_argument("--input-wav", type=Path, help="start with empty tracks, record from this PCM WAV and export takes on exit")
    audio.add_argument(
        "--meter-wav", type=Path, help="16-bit PCM WAV, one channel per track on V-Track 1"
    )
    args = p.parse_args()
    if args.startgem and not args.sidecart_control:
        p.error("--startgem requires a C-drive SidecarTridge control build and --sidecart-control")
    return args


def finish_child(child, fifo):
    if child.poll() is None:
        try:
            fd = os.open(fifo, os.O_WRONLY | os.O_NONBLOCK)
            with os.fdopen(fd, "wb") as output:
                output.write(b"hatari-shortcut quit\n")
            child.wait(4)
            return
        except (OSError, subprocess.TimeoutExpired) as exc:
            print(f"Hatari could not quit through its control pipe: {exc}", file=sys.stderr)
        child.terminate()
        try:
            child.wait(3)
        except subprocess.TimeoutExpired:
            child.kill()
            child.wait()


class Panel:
    def __init__(self, root, model):
        self.root, self.model = root, model
        root.title("Virtual VS-1680")
        root.configure(bg=BG)
        root.minsize(650, 455)
        sw, sh = root.winfo_screenwidth(), root.winfo_screenheight()
        width, height = min(810, sw - 20), min(635, sh - 65)
        root.geometry(f"{width}x{height}+{max(0, sw - width - 18)}+20")
        header = tk.Frame(root, bg=BG)
        header.pack(fill="x", padx=16, pady=(12, 0))
        tk.Label(header, text="Virtual VS-1680", bg=BG, fg=INK, font=("Inter", 21, "bold")).pack(
            side="left"
        )
        self.activity = tk.Label(header, bg=BG, fg=TEAL, font=(MONO, 10))
        self.activity.pack(side="right")
        transport = tk.Frame(root, bg=FIELD)
        transport.pack(fill="x", padx=16, pady=8)
        self.timer = tk.Label(transport, bg=FIELD, fg=INK, font=(MONO, 19, "bold"))
        self.timer.pack(side="left", padx=8, pady=4)
        self.status = tk.Label(transport, bg=FIELD, font=(MONO, 11, "bold"), width=10)
        self.status.pack(side="left")
        for text, cmd in [("Rewind", 5), ("Play", 3), ("Stop", 1)]:
            ttk.Button(
                transport, text=text, width=7, command=lambda n=cmd: self.model.transport(n)
            ).pack(side="left", padx=2)
        self.sync = tk.StringVar(value=model.sync)
        selector = ttk.Combobox(
            transport, textvariable=self.sync, values=("Clock", "MTC"), width=6, state="readonly"
        )
        selector.pack(side="right", padx=8)
        selector.bind("<<ComboboxSelected>>", self.select_sync)
        self.pulses = tk.Label(transport, bg=FIELD, fg=DIM, font=(MONO, 9))
        self.pulses.pack(side="right", padx=3)

        leader = tk.Frame(root, bg=BG)
        leader.pack(fill="x", padx=18)
        title = "Track mixer · WAV peaks" if model.meter_wav is not None else "Track mixer"
        tk.Label(leader, text=title, bg=BG, fg=INK, font=("Inter", 13, "bold")).pack(side="left")
        self.bank = 0
        self.bank_button = ttk.Button(leader, text="Show 9–16", command=self.bank_change)
        self.bank_button.pack(side="right")
        self.slot = tk.StringVar(value="1")
        self.store = ttk.Button(leader, text="Store locator", command=self.store_locator)
        self.store.pack(side="right", padx=(3, 12))
        ttk.Combobox(
            leader, textvariable=self.slot, values=tuple(range(1, 9)), width=2, state="readonly"
        ).pack(side="right")
        self.strips = tk.Canvas(root, height=170, bg=FIELD, highlightthickness=0)
        self.strips.pack(fill="both", expand=True, padx=16, pady=(5, 4))
        self.strips.bind("<Button-1>", self.fader_press)
        self.strips.bind("<B1-Motion>", self.fader_drag)
        self.strips.bind("<Configure>", lambda _: self.paint())
        self.drag_ch = None
        self.last_paint = None

        line = tk.Frame(root, bg=BG)
        line.pack(fill="x", padx=16, pady=4)
        tk.Label(line, text="MIDI traffic", bg=BG, fg=INK, font=("Inter", 13, "bold")).pack(
            side="left"
        )
        tk.Label(
            line, text="RX  Hatari → VS     TX  VS → Hatari", bg=BG, fg=DIM, font=(MONO, 10)
        ).pack(side="right")
        self.trace = tk.Text(
            root,
            bg="#101616",
            fg=INK,
            font=(MONO, 10),
            height=8,
            wrap="none",
            highlightthickness=0,
            padx=8,
            pady=5,
            state="disabled",
        )
        self.trace.pack(fill="both", expand=True, padx=16, pady=(0, 12))
        self.trace.tag_configure("TX", foreground=TEAL)
        self.trace.tag_configure("RX", foreground=INK)
        self.last_log = 0

    def select_sync(self, _):
        self.model.set_sync(self.sync.get())

    def bank_change(self):
        self.bank = 8 - self.bank
        self.bank_button.configure(text="Show 1–8" if self.bank else "Show 9–16")
        self.paint()

    def store_locator(self):
        i = int(self.slot.get()) - 1
        self.model.locators[i] = self.model.position()
        self.store.configure(
            text="Stored %d · %02d:%02d:%02d:%02d" % ((i + 1,) + timecode(self.model.locators[i]))
        )

    def fader_press(self, event):
        height = self.strips.winfo_height()
        if not 45 <= event.y <= height - 46:
            self.drag_ch = None
            return
        self.drag_ch = self.bank + min(7, max(0, event.x * 8 // self.strips.winfo_width()))
        self.fader_drag(event)

    def fader_drag(self, event):
        if self.drag_ch is None:
            return
        travel = max(1, self.strips.winfo_height() - 91)
        value = round(127 * (1 - min(1, max(0, (event.y - 45) / travel))))
        ch = self.drag_ch
        if self.model.params[LEVEL + ch] != value:
            self.model.control(ch, 7, value)
            self.model.send((176 + ch, 7, value), f"Panel fader {ch + 1}")
            self.paint()

    def paint(self):
        if self.sync.get() != self.model.sync:
            self.sync.set(self.model.sync)
        cv = self.strips
        w, h = cv.winfo_width(), cv.winfo_height()
        if w <= 1 or h <= 91:
            return
        cv.delete("all")
        m = self.model
        for i in range(8):
            ch = i + self.bank
            x0 = i * w / 8
            x = (i + 0.5) * w / 8
            level = m.params[LEVEL + ch]
            status = m.params[STATUS + ch]
            color = AMBER if status in (2, 0x22, 0x41) else TEAL
            cv.create_line(x0, 0, x0, h, fill=BG, width=2)
            cv.create_text(x, 14, text=f"TRK {ch + 1:02}", font=(MONO, 11, "bold"), fill=INK)
            cv.create_text(x, 32, text=STATUS_NAMES[status], font=(MONO, 9), fill=color)
            top, bottom = 45, h - 46
            cap = bottom - (bottom - top) * level / 127
            cv.create_line(x, top, x, bottom, fill="#465650", width=4)
            cv.create_line(x, cap, x, bottom, fill=TEAL, width=4)
            cv.create_rectangle(x - 12, cap - 2, x + 12, cap + 2, fill=TEAL, outline="")
            if m.meter_wav is not None:
                peak = m.track_meters[ch]
                mx = x + 22
                cv.create_line(mx, top, mx, bottom, fill="#465650", width=4)
                if peak:
                    cv.create_line(
                        mx,
                        bottom - (bottom - top) * peak / 54,
                        mx,
                        bottom,
                        fill=AMBER if peak >= 53 else TEAL,
                        width=4,
                    )
            lamp = (
                AMBER if m.notes[ch] else TEAL if m.clock() - m.activity[ch] < 0.35 else "#42504e"
            )
            cv.create_oval(x0 + 8, 10, x0 + 14, 16, fill=lamp, outline="")
            cv.create_text(
                x,
                h - 29,
                text=f"Lv {level:3}   V{m.params[TAKE + ch] + 1}",
                font=(MONO, 9),
                fill=INK,
            )
            cv.create_text(x, h - 12, text=f"Pan {m.params[PAN + ch]}", font=(MONO, 9), fill=DIM)

    def refresh(self):
        m = self.model
        self.timer.configure(text="%02d:%02d:%02d:%02d" % timecode(m.position()))
        self.status.configure(text=m.mode, fg=AMBER if m.mode == "Recording" else TEAL)
        self.activity.configure(
            text=f"ID {m.device + 1}    RX {m.counts['RX']} B    TX {m.counts['TX']} B"
        )
        self.pulses.configure(
            text=f"{m.clock_count} × F8" if m.sync == "Clock" else f"{m.mtc_count} × F1"
        )
        key = (
            m.message_no,
            self.bank,
            tuple(m.track_meters),
            tuple(m.clock() - v < 0.35 for v in m.activity),
        )
        if self.last_paint != key:
            self.paint()
            self.last_paint = key
        if self.last_log == m.message_no:
            return
        self.trace.configure(state="normal")
        for index, direction, label, packet in m.log:
            if index > self.last_log:
                self.trace.insert(
                    "end", f"{direction}  {label:<25}  {packet.hex(' ').upper()}\n", direction
                )
        rows = int(self.trace.index("end-1c").split(".")[0])
        if rows > 160:
            self.trace.delete("1.0", f"{rows - 159}.0")
        self.trace.see("end")
        self.trace.configure(state="disabled")
        self.last_log = m.message_no


def run(args):
    for source in (args.rom, args.disk):
        if not source.is_file():
            raise FileNotFoundError(source)
    if args.run_dir:
        folder = args.run_dir.resolve()
        folder.mkdir(mode=0o700, parents=True, exist_ok=True)
        if any(folder.iterdir()):
            raise ValueError("Run directory must be empty")
    else:
        folder = Path(tempfile.mkdtemp(prefix="virtual-vs-"))
    print("Bench files", folder, flush=True)
    disk = folder / "studio.st"
    shutil.copyfile(args.disk, disk)
    incoming, outgoing = folder / "from-hatari", folder / "to-hatari"
    for path in (incoming, outgoing):
        os.mkfifo(path, 0o600)
    with ExitStack() as stack:
        rx = os.open(incoming, os.O_RDONLY | os.O_NONBLOCK)
        stack.callback(os.close, rx)
        tx = os.open(outgoing, os.O_RDWR | os.O_NONBLOCK)
        stack.callback(os.close, tx)
        pending = bytearray()
        source = None
        audio_input = args.input_wav or args.meter_wav
        if audio_input is not None:
            source = stack.enter_context(wave.open(str(audio_input), "rb"))
            if source.getsampwidth() != 2 or not 1 <= source.getnchannels() <= 16:
                raise ValueError("Meter WAV requires 16-bit PCM with 1 to 16 channels")
        model = Recorder(pending.extend, args.device, args.sync, meter_wav=source,
                         song_name=args.song_name, preload=args.input_wav is None)
        window = tk.Tk()
        stack.callback(window.destroy)
        panel = Panel(window, model)
        log = stack.enter_context((folder / "traffic.jsonl").open("w", buffering=1))
        hatlog = stack.enter_context((folder / "hatari.log").open("w"))
        command = [
            "hatari",
            "--machine",
            "st",
            "--memsize",
            "1",
            "--monitor",
            "rgb",
            "--tos",
            str(args.rom.resolve()),
            *(["--disk-a", str(disk)] if not args.startgem else []),
            "--midi-in",
            str(outgoing),
            "--midi-out",
            str(incoming),
            "--joy1",
            "keys",
            "--borders",
            "off",
            "--zoom",
            "1",
            "--statusbar",
            "off",
            "--sound",
            "off",
            "--confirm-quit",
            "off",
            "--cmd-fifo",
            "control",
            "--trace",
            "gemdos",
            "--trace-file",
            "gemdos.log",
            "--fast-forward",
            "off",
        ]
        if args.sidecart_control:
            from sidecart import emulator
            command.extend(emulator.prepare(folder))
            if args.startgem:
                drive = folder / "C"
                studio = drive / "VSSTUDIO"
                studio.mkdir()
                for name in ("VSTUDIO.PRG", "VSTUDIO.RSC"):
                    subprocess.run(["mcopy", "-i", disk, "::" + name, studio / name], check=True)
                (drive / "AUTO").mkdir()
                shutil.copyfile(args.startgem, drive / "AUTO" / "STARTGEM.PRG")
                (drive / "STARTGEM.INF").write_bytes(b"C:\\VSSTUDIO\\VSTUDIO.PRG\r\n")
                # Keep the desktop in Medium without opening an empty floppy drive.
                desktop = drive / "DESKTOP.INF"
                desktop.write_bytes(desktop.read_bytes().replace(b"A:\\*.*@", b"C:\\VSSTUDIO\\*.*@"))
            device=emulator.attach(folder,stack)
            link=folder/"studio.link"
            relay=stack.enter_context(subprocess.Popen(
                [sys.executable,ROOT/"sidecart/relay.py","--tty",device,"--directory",link]))
            stack.callback(relay.terminate)
            print("Studio control: --link",link,flush=True)
        # With STARTGEM the normal TOS 1.00 boot launches Studio from drive C.
        panel.trace.configure(state="normal")
        panel.trace.insert("end", "Starting Studio from C.\n" if args.startgem else "Open VSTUDIO.PRG in Hatari's drive A.\n")
        panel.trace.configure(state="disabled")
        child = subprocess.Popen(command, cwd=folder, stdout=hatlog, stderr=hatlog)
        stack.callback(finish_child, child, folder / "control")
        error = []
        last_snapshot = 0
        last_logged = 0
        previous_state = None

        def persist():
            nonlocal last_logged
            for index, direction, desc, payload in model.log:
                if index > last_logged:
                    log.write(
                        json.dumps(
                            dict(
                                seq=index,
                                direction=direction,
                                message=desc,
                                hex=payload.hex(" "),
                                time=time.time(),
                            )
                        )
                        + "\n"
                    )
                    last_logged = index

        def update_state():
            nonlocal previous_state
            data = dict(
                mode=model.mode,
                seconds=model.position(),
                device=model.device + 1,
                rx_bytes=model.counts["RX"],
                tx_bytes=model.counts["TX"],
                sync=model.sync,
                clock_pulses=model.clock_count,
                mtc_pieces=model.mtc_count,
                meters_enabled=bool(model.params[METER_TX]),
                locators=list(model.locators),
                tracks=[
                    dict(
                        level=model.params[LEVEL + i],
                        pan=model.params[PAN + i],
                        status=STATUS_NAMES[model.params[STATUS + i]],
                        take=model.params[TAKE + i] + 1,
                        meter=model.track_meters[i],
                    )
                    for i in range(16)
                ],
            )
            if data == previous_state:
                return
            previous_state = data
            temp = folder / "state.tmp"
            temp.write_text(json.dumps(data) + "\n")
            temp.replace(folder / "state.json")

        def poll():
            nonlocal last_snapshot
            try:
                if child.poll() is not None:
                    if child.returncode:
                        raise RuntimeError(f"Hatari exited {child.returncode}. See {hatlog.name}")
                    window.quit()
                    return
                try:
                    data = os.read(rx, 8192)
                except BlockingIOError:
                    data = b""
                if data:
                    # Flush packet logs before the bounded GUI history can rotate.
                    for i in range(0, len(data), 64):
                        model.feed(data[i : i + 64])
                        persist()
                model.tick()
                persist()
                if pending:
                    try:
                        n = os.write(tx, pending)
                        del pending[:n]
                    except BlockingIOError:
                        if len(pending) > 65536:
                            raise RuntimeError("Hatari MIDI input stopped draining")
                if time.monotonic() - last_snapshot >= 0.10:
                    panel.refresh()
                    update_state()
                    last_snapshot = time.monotonic()
                window.after(5, poll)
            except (OSError, RuntimeError, ValueError) as exc:
                error.append(exc)
                window.quit()

        window.protocol("WM_DELETE_WINDOW", window.quit)
        previous = signal.signal(signal.SIGTERM, lambda *_: window.quit())
        stack.callback(signal.signal, signal.SIGTERM, previous)
        window.after(1, poll)
        window.mainloop()
        persist()
        update_state()
        if error:
            raise error[0]
        if args.input_wav:
            if model.mode == "Recording":
                model.transport(1)
            model.audio.export_takes(folder / "takes")


if __name__ == "__main__":
    try:
        run(arguments())
    except (OSError, EOFError, wave.Error, ValueError, RuntimeError, tk.TclError) as exc:
        print(f"Virtual VS-1680: {exc}", file=sys.stderr)
        sys.exit(1)
