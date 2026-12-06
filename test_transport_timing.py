"""Boot the text remote and check its timing display against delayed MIDI returns."""

import os
import re
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Event

from test_studio_hatari import until
from virtual_vs_midi import Recorder


def text_rows(frame, rom):
    # ST Medium is 80x25 text cells. Match the ROM glyphs actually on screen.
    background = frame.getpixel((639, 0))

    def glyph(col, row):
        return bytes(
            sum(
                (frame.getpixel((8 * col + x, 16 * row + 2 * y)) != background) << (7 - x)
                for x in range(8)
            )
            for y in range(8)
        )

    def row(n, alphabet):
        return "".join(alphabet.get(glyph(i, n), "?") for i in range(40)).rstrip()

    title = "MMC to MIDI return"
    sample = glyph(0, 0)
    for base in range(len(rom) - 2048):
        i = base + ord("M")
        if rom[i] != sample[0] or rom[i : i + 2048 : 256] != sample:
            continue
        alphabet = {rom[base + c : base + c + 2048 : 256]: chr(c) for c in range(32, 127)}

        if row(0, alphabet).startswith(title):
            return [row(n, alphabet) for n in range(1, 12)]
    return []


def exercise(bench, rom):
    bench.point_at_program("VSREMOTE.TOS")
    bench.control("hatari-event doubleclick")
    until(
        lambda: 'VSREMOTE.TOS"' in bench.trace() and "Cnecin" in bench.trace(), "text remote menu"
    )
    bench.control("hatari-option --fast-forward off")
    bench.key("l")
    bench.key("n")
    assert not bench.sent(), "cancelled test sent MIDI"
    rom = rom.read_bytes()

    def trial(return_transport):
        first = len(bench.sent())
        done = Event()
        pending = []

        def transmit(packet):
            if packet in (b"\xfa", b"\xfb", b"\xfc"):
                if return_transport:
                    delay = 0.12 if packet == b"\xfc" else 0.06
                    pending.append((time.monotonic() + delay, packet))
            else:
                os.write(bench.midi, packet)

        recorder = Recorder(transmit)

        def pump():
            offset = first
            while not done.wait(0.002):
                data = bench.sent()
                recorder.feed(data[offset:])
                offset = len(data)
                recorder.tick()
                while pending and time.monotonic() >= pending[0][0]:
                    os.write(bench.midi, pending.pop(0)[1])

        with ThreadPoolExecutor(max_workers=1) as pool:
            worker = pool.submit(pump)
            try:
                os.write(bench.midi, bytes((250, 248, 252)))
                bench.key("l")
                bench.key("y")

                def results():
                    lines = text_rows(bench.screenshot("transport-timing"), rom)
                    return lines if "Press a key for the menu." in lines else []

                until(results, "terminal timing results", 18)
                lines = [line for line in results() if line.startswith("Play ")]
            finally:
                done.set()
            worker.result()
        pair = bytes.fromhex("f0 7f 10 06 03 f7 f0 7f 10 06 01 f7")
        assert bench.sent()[first:] == pair * (3 if return_transport else 1)
        assert recorder.mode == "Stopped"
        if return_transport:
            assert len(lines) == 3
            for line in lines:
                match = re.fullmatch(r"Play (\d+) ms +Stop (\d+) ms", line)
                assert match, line
                play, stop = map(int, match.groups())
                assert 40 <= play <= 180 and 95 <= stop <= 240, (play, stop)
        else:
            assert lines == ["Play no return   Stop no return"], lines
        print("PASS", lines, flush=True)
        bench.key("0x39")

    trial(True)
    trial(False)
    bench.key("q")
    until(lambda: "Pterm(0)" in bench.trace(), "normal text remote exit")
    bench.control("hatari-shortcut quit")
