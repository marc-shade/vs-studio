"""Exercise the serial client and production bridge dispatcher against Studio running in Hatari."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import pty
from queue import Queue
from statistics import median
import time
import subprocess
import sys
from threading import Event
import tty

HERE = Path(__file__).resolve().parent


def prepare(folder):
    root = folder / "C"
    mailbox = root / "VSCTRL"
    mailbox.mkdir(parents=True)
    (mailbox / "READY.VS1").write_bytes(b"VS1\n")
    # This is a real command left over from before the application launched.
    (mailbox / "REQUEST.JSN").write_bytes(b'{"v":1,"id":"00000000000000aa","op":"A"}\n')
    (root / "DESKTOP.INF").write_bytes((HERE.parent / "DESKTOP.INF").read_bytes())
    subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror",
                    HERE / "bridge.c", HERE / "bench_bridge.c", "-o", folder / "bridge"], check=True)
    return ["--harddrive", str(root), "--gemdos-drive", "C", "--alert-level", "fatal"]


def exercise(bench, rom):
    from test_studio_hatari import until, stop
    folder = bench.folder
    master, slave = pty.openpty()
    with ExitStack() as stack:
        stack.callback(os.close, master)
        stack.callback(os.close, slave)
        tty.setraw(slave)
        device = os.ttyname(slave)
        bridge = subprocess.Popen([folder / "bridge"], cwd=folder / "C/VSCTRL",
                                  stdin=master, stdout=master)
        stack.callback(stop, bridge)

        def request(action, rc=0):
            proc = subprocess.run([sys.executable, HERE / "control.py", "--tty", device, action],
                                  text=True, capture_output=True, timeout=10)
            if proc.returncode != rc:
                raise RuntimeError(f"{action}: exit {proc.returncode}, {proc.stdout} {proc.stderr}")
            state = json.loads(proc.stdout)
            print(action, state, flush=True)
            return state

        def page(name, point):
            until(lambda: bench.screenshot(name).getpixel(point) == (0,170,136), name)

        from virtual_vs_midi import Recorder
        events = Queue()
        class TimedRecorder(Recorder):
            def transport(self, cmd):
                mode=super().transport(cmd)
                events.put((cmd,time.monotonic_ns()))
                return mode

        model = TimedRecorder(lambda packet: os.write(bench.midi,packet))
        original_params = model.params.copy()
        finished = Event()
        def recorder():
            with (folder / "out.bin").open("rb", buffering=0) as wire:
                while not finished.wait(.005):
                    model.feed(wire.read(8192))
                    model.tick()
        pool = stack.enter_context(ThreadPoolExecutor(max_workers=1))
        worker = pool.submit(recorder)
        stack.callback(finished.set)
        bench.launch()
        page("initial-Tracks",(96,2))
        assert request("state")["page"] == "Tracks"
        from test_identity_hatari import session_reader
        bench.key("0x05")
        read=session_reader(bench,rom)
        f=bench.screenshot("virtual-recorder-identity")
        assert read(f,390,98,7)=="VS-1680" and read(f,374,109,2)=="17"
        print("Virtual VS identity round trip shown by Studio:",read(f,505,109,4).strip(),"ms")
        bench.key("0x02")
        page("local-Tracks",(96,2))
        outbound=len(bench.sent())
        assert request("arrange")["page"] == "Arrange"
        page("host-Arrange",(181,2))
        assert request("tracks")["page"] == "Tracks"
        page("host-Tracks",(96,2))
        bench.click(445,31)
        bench.joystick("Right")
        assert request("state")["strip"] == 7
        bench.key("r")
        busy=request("arrange",2)
        assert busy["result"]=="busy" and busy["page"]=="Tracks"
        bench.key("n")
        bench.key("0x03")
        assert request("state")["page"]=="Arrange"
        assert request("tracks")["page"]=="Tracks"
        page("restored-Tracks",(96,2))
        traffic=bench.sent()[outbound:]
        assert len(traffic)%14==0 and all(traffic[i:i+6]==bytes.fromhex("f0 41 10 00 0e 11")
                                          for i in range(0,len(traffic),14)),traffic.hex()
        # Wall time from writing a Hatari key event to the virtual recorder
        # processing its MMC packet. No GUI helper sleeps inside this interval.
        samples = {"play": [], "stop": []}
        for _ in range(12):
            for key, action, command in (("p","play",3),("s","stop",1)):
                with (folder / "control").open("wb",buffering=0) as fifo:
                    began=time.monotonic_ns()
                    fifo.write(f"hatari-event keypress {key}\n".encode())
                received,done=events.get(timeout=4)
                assert received==command,(command,received)
                samples[action].append((done-began)/1e6)
                time.sleep(.13)
        (folder/"key-to-virtual-vs-ms.json").write_text(json.dumps(samples)+"\n")
        for action,values in samples.items():
            print(f"{action} key to virtual VS, {len(values)} trials, median {median(values):.1f} ms, "
                  f"range {min(values):.1f} to {max(values):.1f} ms",flush=True)
        bench.key("q")
        until(lambda: "Pterm(0)" in bench.trace(),"Studio did not exit cleanly")
        finished.set()
        worker.result(timeout=2)
        assert model.counts["RX"]>0 and model.counts["TX"]>0
        assert model.mode=="Stopped" and model.params==original_params
        print("Virtual VS MIDI bytes",model.counts,flush=True)
        expired = subprocess.run([sys.executable, HERE / "control.py", "--tty", device, "state"],
                                 capture_output=True, text=True, timeout=10)
        assert expired.returncode == 1 and "SidecarTridge received the request." in expired.stderr, expired
        print("PASS cartridge acknowledged receipt with Studio closed")
        proc=subprocess.run([sys.executable,HERE/"control.py","--timeout","1","--tty",device,"state"],
                            capture_output=True, text=True)
        assert proc.returncode==1 and "no matching Studio" in proc.stderr,proc
        bench.control("hatari-shortcut quit")
        print("PASS serial state, stale startup request, both page screenshots, local input, "
              "modal protection, MIDI reads only, clean exit and missing-guest timeout")
