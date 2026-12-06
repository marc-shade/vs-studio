"""Exercise the serial client and production bridge dispatcher against Studio running in Hatari."""
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
from queue import Queue
from statistics import median
import time
import subprocess
import sys
from threading import Event
from sidecart import emulator

HERE = Path(__file__).resolve().parent


def prepare(folder):
    options=emulator.prepare(folder)
    (folder / "C/VSCTRL/REQUEST.JSN").write_bytes(b'{"v":1,"id":"00000000000000aa","op":"A"}\n')
    return options


def exercise(bench, rom):
    from test_studio_hatari import until
    folder = bench.folder
    with ExitStack() as stack:
        device=emulator.attach(folder,stack)

        def request(action, *args, rc=0):
            proc = subprocess.run([sys.executable, HERE / "control.py", "--tty", device, action, *map(str,args)],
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
        busy=request("arrange",rc=2)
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
        from PIL import Image
        from virtual_vs_midi import LEVEL
        assert model.params == original_params
        for name in ("Editor","Session","Takes","Audio","Joystick","Tracks","Arrange"):
            assert request("page",name.lower())["page"] == name
        for i,name in enumerate(("tracks-1-8","tracks-9-16","inputs","eq-aux","effects","routing")):
            assert request("desk",name)["desk"] == i

        assert request("desk","tracks-1-8")["strip"] == 1
        assert request("joy","right","up")["strip"] == 2
        until(lambda: model.params[LEVEL+1]==original_params[LEVEL+1]+1, "remote stick chord")
        request("drag",24,70,24,133)
        until(lambda: model.params[LEVEL]==0,"drag endpoint")
        request("hold",24,133)
        request("move",24,102)
        until(lambda: model.params[LEVEL]==62,"drag intermediate")
        request("release",24,70)
        until(lambda: model.params[LEVEL]==127,"drag release")
        request("move",24,133,rc=2)
        assert model.params[LEVEL]==127
        # Retransmit a non-idempotent trim over the real mailbox with the same ID.
        from sidecart.control import connection,transact
        with connection(device) as fd:
            token="abcdef1234567890"
            first=transact(fd,"K",[ord("-")],6,token)
            assert first["result"]=="ok"
            until(lambda: model.params[LEVEL]==126,"single trim")
            assert transact(fd,"K",[ord("-")],6,token)==first
            try:
                transact(fd,"K",[ord("+")],6,token)
            except RuntimeError as error:
                assert "id-conflict" in str(error)
            else:
                raise AssertionError("same ID accepted for another action")
        request("info")
        assert model.params[LEVEL]==126
        request("key","+")
        until(lambda: model.params[LEVEL]==127,"restore tested fader")
        print("PASS retransmission applied one trim and rejected conflicting ID")
        request("transport","play")
        until(lambda: model.mode=="Playing","remote play")
        request("transport","stop")
        until(lambda: model.mode=="Stopped","remote stop")
        assert request("transport","record")["prompt"]=="record"
        assert request("page","editor",rc=2)["prompt"]=="record"
        assert request("confirm","yes","exit",rc=2)["prompt"]=="record"
        request("confirm","no","record")
        assert model.mode=="Stopped"

        request("page","session")
        assert request("info")["prompt"]=="none"
        bench.click(10,5)  # Park the hardware cursor outside the compared controls.
        destination=folder/"remote-session.png"
        request("screen",destination)
        with Image.open(destination) as saved:
            assert saved.size==(640,200)
            received=saved.convert("RGB")
        observed=bench.screenshot("hatari-session")
        # Compare every pixel in the controls area below the cursor and timecode.
        observed=observed.resize((640,200),Image.Resampling.NEAREST)
        box=(0,25,640,176)
        assert observed.crop(box).tobytes()==received.crop(box).tobytes()
        assert read(bench.screenshot("guest-model"),390,98,7)=="VS-1680"
        print("PASS all seven pages, six desks, joystick chord, mouse drag and release, "
              "guarded confirmation, transport and pixel-identical session controls")
        request("key","q")
        until(lambda: "Pterm(0)" in bench.trace(),"Studio did not exit cleanly")
        finished.set()
        worker.result(timeout=2)
        assert model.counts["RX"]>0 and model.counts["TX"]>0
        assert model.mode=="Stopped" and model.params[LEVEL]==127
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
