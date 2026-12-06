"""Check one running Studio process under sustained recorder feedback in Hatari."""

import os
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Event

from test_identity_hatari import session_reader
from test_studio_hatari import until
from virtual_vs_midi import METER_TX, Recorder


def exercise(bench, rom, minutes):
    recorder = Recorder(lambda packet: os.write(bench.midi, packet))
    finished = Event()

    def pump():
        with (bench.folder / "out.bin").open("rb", buffering=0) as wire:
            while not finished.wait(0.005):
                recorder.feed(wire.read(8192))
                recorder.tick()

    def page(name, x):
        until(lambda: bench.screenshot(name).getpixel((x, 2)) == (0, 170, 136), name)

    def crash_record(name):
        out = bench.folder / name
        bench.control("hatari-debug savebin " + name + " $380 #108")
        until(lambda: out.exists() and out.stat().st_size == 108, name)
        return out.read_bytes()

    with ThreadPoolExecutor(max_workers=1) as pool:
        worker = pool.submit(pump)
        try:
            bench.launch()
            before = crash_record("soak-before.bin")
            bench.key("0x05")
            read = session_reader(bench, rom)
            assert read(bench.screenshot("soak-model"), 390, 98, 7) == "VS-1680"
            original_meter = recorder.params[METER_TX]
            if not original_meter:
                bench.click(470, 146)
                until(lambda: recorder.params[METER_TX] != 0, "enable recorder meters")
            began = time.monotonic()
            count = 0
            while time.monotonic() - began < minutes * 60:
                bench.key("0x02")
                page("soak-tracks", 96)
                clocks = recorder.clock_count
                bench.key("p")
                until(lambda: recorder.mode == "Playing", "recorder play")
                bench.key("0x03")
                page("soak-arrange", 181)
                remaining = minutes * 60 - (time.monotonic() - began)
                finished.wait(max(1, min(50, remaining)))
                if worker.done():
                    worker.result()
                assert recorder.clock_count > clocks, "recorder clock stalled"
                bench.key("s")
                until(lambda: recorder.mode == "Stopped", "recorder stop")
                bench.click(377, 5)
                page("soak-session", 351)
                assert read(bench.screenshot("soak-model"), 390, 98, 7) == "VS-1680"
                count += 1
                print(
                    f"Session {count}: {time.monotonic() - began:.1f}s, "
                    f"{recorder.clock_count} clocks, MIDI bytes {recorder.counts}",
                    flush=True,
                )
            if not original_meter:
                bench.click(470, 146)
                until(lambda: recorder.params[METER_TX] == original_meter, "restore meter setting")
            assert crash_record("soak-after.bin") == before, "TOS exception record changed"
            bench.key("q")
            until(lambda: "Pterm(0)" in bench.trace(), "clean Studio exit")
            bench.control("hatari-shortcut quit")
        finally:
            finished.set()
        worker.result()
    print(
        f"PASS {minutes} wall-clock minutes, {count} transport cycles, "
        "mouse and keyboard page checks, unchanged crash record, normal exit",
        flush=True,
    )
