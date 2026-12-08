"""Connect Hatari's emulated MIDI ports to the virtual VS-1680 during a Drives run."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import os
from queue import Empty, Queue
from threading import Event
import time

from sidecart.control import transact
from sidecart.linux.gem_cycle import hatari_command, video_frame
from virtual_vs_midi import MidiStream, Recorder


class RecorderBench:
    def __init__(self, work):
        self.work = work
        self.atari_out = work / "atari-midi-out.bin"
        self.recorder_out = work / "recorder-midi-out.bin"
        self.panel = Queue()

    def attach(self, stack):
        fifo = self.work / "atari-midi-in.fifo"
        os.mkfifo(fifo, 0o600)
        self.atari_out.touch()
        wire = stack.enter_context(self.atari_out.open("rb", buffering=0))
        capture = stack.enter_context(self.recorder_out.open("wb", buffering=0))
        tx = os.open(fifo, os.O_RDWR | os.O_NONBLOCK)
        stack.callback(os.close, tx)
        finished = Event()
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=1))
        self.worker = pool.submit(self.pump, wire, tx, capture, finished)
        stack.callback(self.worker.result)
        stack.callback(finished.set)
        return ["--midi-in", fifo, "--midi-out", self.atari_out]

    def pump(self, wire, tx, capture, finished):
        pending = bytearray()
        model = Recorder(pending.extend)
        while not finished.wait(.005):
            model.feed(wire.read(8192))
            try:
                level = self.panel.get_nowait()
            except Empty:
                level = None
            if level is not None:
                model.control(0, 7, level)
                model.send((0xb0, 7, level), "Panel fader 1")
            model.tick()
            if pending:
                try:
                    n = os.write(tx, pending)
                except BlockingIOError:
                    if len(pending) > 65536:
                        raise RuntimeError("Hatari MIDI input stopped draining")
                    continue
                capture.write(pending[:n])
                del pending[:n]

    def wait(self, check, description):
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            if self.worker.done():
                self.worker.result()
                raise RuntimeError("virtual recorder stopped")
            if check():
                return
            time.sleep(.025)
        raise TimeoutError(description)

    def cap(self, fifo, level):
        top = 70 + (127 - level) * 61 // 127

        def visible():
            frame = video_frame(fifo, self.work, full_color=True)
            cap = frame.crop((14, top, 34, top + 4))
            if cap.getcolors() == [(80, (0, 170, 136))]:
                frame.save(self.work / f"track-1-level-{level}.png")
                return True
            return False

        self.wait(visible, f"track 1 fader cap did not appear at level {level}")

    @contextmanager
    def playback(self, usb, wifi, fifo, record):
        def command(port, op, args, token=None, page="Tracks"):
            reply = transact(port, op, args, None, token)
            if reply["result"] != "ok" or reply["page"] != page:
                raise RuntimeError(f"unexpected Studio response {reply}")
            return reply

        def packets(path):
            return list(MidiStream().feed(path.read_bytes()))

        def visible_page(name, selected, other):
            frame = video_frame(fifo, self.work, full_color=True)
            if (frame.getpixel((selected, 2)), frame.getpixel((other, 2))) == (
                    (0, 170, 136), (0, 0, 34)):
                frame.save(self.work / f"playing-{name}.png")
                return True
            return False

        self.cap(fifo, 100)
        play = command(usb, "C", [196, 17])
        self.wait(lambda: packets(self.recorder_out).count(b"\xf8") >= 4,
                  "virtual VS did not advance its MIDI clock")
        self.panel.put(0)
        self.cap(fifo, 0)
        clocks_before = packets(self.recorder_out).count(b"\xf8")
        hatari_command(fifo, "hatari-event keypress 0x03")
        self.wait(lambda: visible_page("Arrange", 181, 96), "Atari key 2 did not open Arrange")
        command(wifi, "S", [], page="Arrange")
        command(usb, "C", [112, 5])
        self.wait(lambda: visible_page("Tracks", 96, 181), "Tracks click did not restore mixer")
        self.wait(lambda: packets(self.recorder_out).count(b"\xf8") > clocks_before,
                  "recorder clock stopped during navigation")
        # A retry across interfaces must yield one physical fader adjustment.
        trim = command(wifi, "K", [ord("+")])
        if command(usb, "K", [ord("+")], trim["id"]) != trim:
            raise RuntimeError("USB retry changed the Wi-Fi trim acknowledgement")
        if b"\xb0\x07\x00" not in packets(self.recorder_out):
            raise RuntimeError("missing recorder panel movement on the MIDI return wire")
        with self.recorder_out.open("rb") as wire:
            wire.seek(0, os.SEEK_END)

            def check_clock():
                if self.worker.done():
                    self.worker.result()
                # MIDI real-time bytes retain their meaning inside other messages.
                chunk = wire.read()
                clocks = chunk.count(b"\xf8")
                if not clocks or b"\xfc" in chunk:
                    raise RuntimeError("recorder clock stopped during Studio idle")
                record("studio_midi_clock", pulses=clocks)

            yield check_clock
        stop = command(wifi, "C", [252, 17])
        self.wait(lambda: b"\xfc" in self.recorder_out.read_bytes(), "virtual VS did not stop")
        output = packets(self.atari_out)
        mmc = [p for p in output if p[:2] == b"\xf0\x7f"]
        levels = [p for p in output if p[:2] == b"\xb0\x07"]
        if mmc != [bytes.fromhex("f0 7f 10 06 03 f7"), bytes.fromhex("f0 7f 10 06 01 f7")]:
            raise RuntimeError(f"unexpected MMC traffic {mmc!r}")
        if levels != [bytes.fromhex("b0 07 01")]:
            raise RuntimeError(f"expected one trim and no panel fader echo, received {levels!r}")
        timing = bytes(b for b in self.recorder_out.read_bytes() if b in (0xfa, 0xfb, 0xf8, 0xfc))
        clocks = timing.count(b"\xf8")
        if timing != b"\xfa" + b"\xf8" * clocks + b"\xfc":
            raise RuntimeError("expected one Start, clock pulses, then one Stop from the VS")
        record("studio_midi", usb_play=play["id"], wifi_stop=stop["id"], trim_id=trim["id"],
               mmc=[p.hex(" ") for p in mmc], fader=[p.hex(" ") for p in levels],
               clocks=clocks)
