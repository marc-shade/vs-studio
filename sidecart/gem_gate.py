"""Exercise both USB command channels from a cold TOS desktop on a private test disk."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import shutil
import signal
import subprocess
import sys
import time

from . import emulator

ROOT = Path(__file__).resolve().parents[1]


def check_file_selection(desktop, work):
    """Exercise the saved drive A window in ST Medium and inspect its file labels."""
    from PIL import Image, ImageOps

    def labels(name):
        path = work / (name + ".png")
        desktop("screen", path)
        with Image.open(path) as screen:
            return [screen.crop((x-20, 72, x+20, 78)).convert("RGB") for x in (104, 176)]

    desktop("click", 76, 21)
    closed = labels("closed-window")
    desktop("dclick", 35, 27)
    initial = labels("opened-window")
    for old, label in zip(closed, initial):
        assert old.tobytes() != label.tobytes(), "A window did not open over the desktop"
        assert label.getextrema() == ((0, 255),) * 3, "expected black text on white"

    for selected, x in enumerate((104, 176)):
        desktop("click", x, 53)
        current = labels(f"selected-file-{selected+1}")
        for i, label in enumerate(initial):
            expected = ImageOps.invert(label) if i == selected else label
            assert current[i].tobytes() == expected.tobytes(), f"unexpected highlight on file {i+1}"
    print("PASS opened drive A and transferred selection between two file icons", flush=True)


def run(args):
    work = args.work.resolve()
    work.mkdir()
    options = emulator.prepare(work)
    if args.check_crash or args.check_ramhold:
        options.extend(["--cmd-fifo", str(work / "hatari.fifo")])
    if args.check_ramhold:
        # Seed only the emulator, at the point the AUTO program requests its
        # resident block. Check all 4 KiB after GEM and Studio have used RAM.
        marker = bytes(range(256)) * 16
        (work / "page.bin").write_bytes(marker)
        (work / "mark.ini").write_text("loadbin page.bin $d000\n")
        (work / "start.ini").write_text("b GemdosOpcode = $31 :once :file mark.ini\n")
        options.extend(["--parse", str(work / "start.ini")])
    disk = work / "studio.st"
    shutil.copyfile(args.disk, disk)
    if args.floppy_accessory:
        installed = subprocess.check_output(["mcopy", "-i", disk, "::GEMCTL.ACC", "-"])
        if installed != args.accessory.read_bytes():
            raise ValueError("the test disk must contain the specified GEMCTL.ACC")
        config = work / "floppy-boot.cfg"
        config.write_text("[HardDisk]\nbBootFromHardDisk = FALSE\n")
        options.extend(["--configfile", str(config)])
    else:
        shutil.copyfile(args.accessory, work / "C/GEMCTL.ACC")
    if args.harddisk_launch:
        install = work / "C/VSSTUDIO"
        install.mkdir()
        for filename in ("VSTUDIO.PRG", "VSTUDIO.RSC"):
            subprocess.run(["mcopy", "-i", disk, "::"+filename, install/filename], check=True)
        if args.upper_image:
            shutil.copyfile(args.upper_image, install / "UPPER.PRG")
        if args.check_ramhold:
            # Run the console program as .TOS for the desktop-only refusal check.
            subprocess.run(["mcopy", "-i", disk, "::AUTO/RAMHOLD.PRG", install/"RAMHOLD.TOS"], check=True)
        inf = work / "C/DESKTOP.INF"
        contents = inf.read_bytes()
        if contents.count(b"A:\\*.*@") != 1:
            raise ValueError("expected one saved drive A window")
        inf.write_bytes(contents.replace(b"A:\\*.*@", b"C:\\VSSTUDIO\\*.*@"))
        # This ROM also consults the desktop file on the mounted floppy.
        subprocess.run(["mcopy", "-o", "-i", disk, inf, "::DESKTOP.INF"], check=True)
        icons = ["::/"+f.name for f in sorted(install.iterdir())]
    else:
        if args.upper_image:
            subprocess.run(["mcopy", "-i", disk, args.upper_image, "::UPPER.PRG"], check=True)
        listing = subprocess.check_output(["mdir", "-b", "-i", disk, "::*"], text=True).splitlines()
        icons = sorted(listing, key=lambda name: (not name.endswith("/"), name.upper()))
    entry = "::/UPPER.PRG" if args.upper_image else "::/VSTUDIO.PRG"
    row, col = divmod(icons.index(entry), 8)

    def cli(script, *params):
        result = subprocess.run([sys.executable, script, *port, *map(str,params)],
                                capture_output=True, text=True, timeout=45)
        if result.returncode:
            raise RuntimeError(f"{script.name} {params}: {result.stdout} {result.stderr}")
        return json.loads(result.stdout)

    def desktop(*params):
        return cli(ROOT/"sidecart/gem_control.py", "--bench", args.bench, *params)

    def studio(*params):
        return cli(ROOT / "sidecart/control.py", *params)

    with ExitStack() as stack:
        device = emulator.attach(work, stack)
        port=["--tty",device]
        if args.relay:
            endpoint=work/"endpoint"
            relay=subprocess.Popen([sys.executable,ROOT/"sidecart/relay.py","--tty",device,"--directory",endpoint,
                                    "--debug-log",work/"remote.jsonl","--pico-stats"])
            def close_relay():
                relay.terminate()
                relay.wait(timeout=5)
            stack.callback(close_relay)
            deadline=time.monotonic()+3
            while not (endpoint/"output").exists():
                if relay.poll() is not None or time.monotonic()>=deadline:
                    raise RuntimeError("relay startup failed")
                time.sleep(.02)
            port=["--link",endpoint]
        log = stack.enter_context((work / "hatari.log").open("w"))
        hatari = subprocess.Popen(["hatari","--machine","st","--memsize","1","--monitor","rgb",
                                   "--tos",args.rom.resolve(),"--disk-a",disk,"--sound","off",
                                   "--fast-forward","on","--confirm-quit","off",
                                   "--trace","gemdos","--trace-file",work/"trace.log",*options],
                                  cwd=work,stdout=log,stderr=log,
                                  env=dict(os.environ,SDL_VIDEODRIVER="dummy",SDL_AUDIODRIVER="dummy"))
        def finish():
            hatari.terminate()
            hatari.wait(timeout=5)
        stack.callback(finish)
        # A command already present at accessory startup is intentionally ignored.
        def wait_trace(pattern, description):
            trace=work/"trace.log"
            deadline=time.monotonic()+30
            while time.monotonic()<deadline and hatari.poll() is None:
                if trace.exists() and re.search(pattern,trace.read_text(errors="replace")):
                    return
                time.sleep(.1)
            raise RuntimeError(description)

        wait_trace(r'Fopen\("C:\\REMOTE\\CMD\.TXT', "GEM accessory did not poll on C")
        time.sleep(.25)
        state=desktop("status")
        assert state["rez"]==1 and state["version"]["inject"] in ("ring","rom"), state
        print("guest accessory",state,flush=True)
        if args.check_crash:
            assert desktop("crash")["crash"] == {"present": False}
            # Use the monitored TOS 1.00 layout on this disposable guest only.
            raw = bytearray(range(108))
            raw[:4] = bytes.fromhex("12345678")
            raw[0x44] = 3
            raw[0x4c:0x5a] = bytes.fromhex("0015000f404a4a792300000f404c")
            (work / "fixture.bin").write_bytes(raw)
            with (work / "hatari.fifo").open("w") as fifo:
                fifo.write("hatari-debug loadbin fixture.bin $380\n")
            expected = {"present": True, "raw_hex": raw.hex(), "exception": 3, "sr": "2300",
                        "pc": "000f404c", "access": "000f404a", "instruction": "4a79"}
            deadline = time.monotonic() + 5
            first = desktop("crash")["crash"]
            while first == {"present": False} and time.monotonic() < deadline:
                first = desktop("crash")["crash"]
            assert first == expected, first
            assert desktop("crash")["crash"] == expected
            print("PASS empty record and two byte-exact reads of the 108-byte debugger fixture",flush=True)
        desktop("screen",work/"before.png")
        if args.check_selection:
            check_file_selection(desktop, work)
        state=desktop("move",37,61)
        assert (state["x"],state["y"])==(37,61),state
        state=desktop("tap","01")
        assert state["ok"],state
        desktop("screen",work/"after-move.png")
        assert (work/"before.png").read_bytes()!=(work/"after-move.png").read_bytes()
        def launch():
            x, y = min(592,104+72*col), 52+40*row
            if not args.upper_image:
                return desktop("launch-studio", x, y)
            # The comparison file takes longer to load on a floppy. Issue one
            # double-click and wait for that launch's own GEMDOS trace.
            trace_path = work / "trace.log"
            trace_offset = trace_path.stat().st_size
            result = desktop("dclick", x, y)
            deadline = time.monotonic() + 120
            while time.monotonic() < deadline and hatari.poll() is None:
                with trace_path.open() as stream:
                    stream.seek(trace_offset)
                    trace = stream.read()
                match = re.search(r'Pexec\(0, "(?:[AC]:\\(?:VSSTUDIO\\)?)?UPPER\.PRG".*?'
                                  r'Mshrink\(0x([0-9A-F]+), [^)]+\) at PC 0x([0-9A-F]+).*?'
                                  r'Fopen\("C:\\VSCTRL\\REQUEST\.JSN', trace, re.S | re.I)
                if match:
                    base, pc = (int(value,16) for value in match.groups())
                    assert base + 0x80100 <= pc < base + 0x80200, match.groups()
                    print(f"PASS Studio startup at ${pc:06x} in upper RAM", flush=True)
                    result["studio"] = studio("state")
                    return result
                time.sleep(.2)
            raise RuntimeError("upper Studio did not reach its command inbox after double-click")
        state=launch()
        assert state["studio"]["page"]=="Tracks", state
        print("double-click",state,flush=True)
        if not args.upper_image:
            wait_trace(r'Pexec\(0, "(?:[AC]:\\(?:VSSTUDIO\\)?)?VSTUDIO\.PRG"', "GEM did not execute Studio")
        wait_trace(r'Fopen\("C:\\VSCTRL\\REQUEST\.JSN', "Studio did not initialize its own mailbox")
        if args.harddisk_launch:
            target = "UPPER" if args.upper_image else "VSTUDIO"
            wait_trace(rf'-> host: [^\n]*/C/VSSTUDIO/{target}\.PRG', "GEM did not load the hard-drive executable")
        assert studio("state")["page"]=="Tracks"
        assert studio("arrange")["page"]=="Arrange"
        assert studio("tracks")["page"]=="Tracks"
        print("GEM launched VSTUDIO.PRG, Studio answered Tracks / Arrange / Tracks",flush=True)
        # Exit through the app and confirm the same accessory resumes on the desktop.
        state=studio("key","q")
        if state["prompt"]=="exit":
            studio("key","y")
        wait_trace(r'Pterm\(0\)', "Studio did not exit")
        assert desktop("status")["ok"]
        desktop("screen",work/"returned.png")
        print("PASS GEM mouse, keyboard, screen, launch, Studio control, exit and GEM reacquisition")
        if args.upper_image:
            # Either copy occupies over half the guest's 1 MiB. A second
            # successful load exercises release of the first program block.
            assert launch()["studio"]["page"] == "Tracks"
            state = studio("key","q")
            if state["prompt"] == "exit":
                studio("key","y")
            wait_trace(r'(?s)(?:Pexec\(0, "[^"]*UPPER\.PRG".*?Pterm\(0\).*?){2}',
                       "upper Studio did not exit twice")
            assert desktop("status")["ok"]
            print("PASS repeated upper-RAM launch and return to GEM", flush=True)
        if args.check_ramhold:
            # A second launch from the desktop gets a different TPA. It must
            # return failure without reserving somebody else's memory.
            late_row, late_col = divmod(icons.index("::/RAMHOLD.TOS"), 8)
            desktop("dclick", min(592,104+72*late_col), 52+40*late_row)
            wait_trace(r'Pexec\(0, "(?:C:\\VSSTUDIO\\)?RAMHOLD\.TOS"[\s\S]+Pterm\(1\)',
                       "late RAMHOLD did not refuse the out-of-range TPA")
            assert desktop("status")["ok"]
            trace = (work / "trace.log").read_text()
            guard = trace.index(r'Pexec(0, "\AUTO\RAMHOLD.PRG"')
            retained = trace.index("Ptermres(", guard)
            assert trace.count("Ptermres(") == 1
            allocations = [int(addr, 16) for addr in re.findall(r"Mshrink\(0x([0-9a-f]+),",
                                                                 trace[retained:], re.I)]
            assert len(allocations) >= 3 and min(allocations) >= 0xe000, allocations
            with (work / "hatari.fifo").open("w") as fifo:
                fifo.write("hatari-debug savebin page-after.bin $d000 $1000\n")
            saved = work / "page-after.bin"
            deadline = time.monotonic() + 5
            while (not saved.exists() or saved.stat().st_size < len(marker)) and time.monotonic() < deadline:
                time.sleep(.02)
            assert saved.read_bytes() == marker
            print("PASS late reservation refused; all 4096 reserved bytes survived boot, Studio and desktop return",flush=True)
        if args.debug_freeze:
            # Suspend only the guest. The real bridge and relay keep running.
            freeze_start = time.monotonic_ns()
            hatari.send_signal(signal.SIGSTOP)
            _, status = os.waitpid(hatari.pid, os.WUNTRACED)
            assert os.WIFSTOPPED(status)
            try:
                try:
                    desktop("status")
                except RuntimeError as exc:
                    if "GEM bridge returned expired" not in str(exc):
                        raise
                else:
                    raise AssertionError("GEM answered while Hatari was suspended")
            finally:
                hatari.send_signal(signal.SIGCONT)
            assert desktop("status")["ok"]
            close_relay()
            events = [json.loads(line) for line in (work/"remote.jsonl").read_text().splitlines()]
            token, = {e["id"] for e in events if e["event"] == "reply" and e.get("channel") == "gem"
                      and e["mono_ns"] >= freeze_start and e["message"].get("result") == "expired"}
            requests = [e for e in events if e["event"] == "usb_tx" and e.get("id") == token]
            assert len(requests) > 1 and all("hello" in e["rc1"] for e in requests)
            assert any(e["event"] == "awaiting_reply" and e["id"] == token for e in events)
            assert any(e["event"] == "reply" and e.get("channel") == "pico"
                       and e["message"]["gem"]["id"] == token and e["message"]["gem"]["pending"]
                       for e in events)
            assert not any(e["event"] == "client_output_dropped" for e in events)
            replies = b"".join(bytes.fromhex(e["hex"]) for e in events if e["event"] == "usb_rx")
            decoded = [json.loads(line) for line in replies.splitlines()]
            assert decoded == [e["message"] for e in events if e["event"] == "reply"]
            screens = {}
            for e in events:
                if e["event"] == "usb_tx" and e.get("message", {}).get("get") == "screen":
                    screens.setdefault(e["id"], {})
                if e["event"] == "reply" and e.get("id") in screens and not e.get("rc1"):
                    msg = e["message"]
                    screens[e["id"]][msg["part"]] = bytes.fromhex(msg["hex"])
            captures = [b"".join(parts[i] for i in range(251)) for parts in screens.values()]
            assert len(captures) == 3 and captures[-1] == (work/"C/REMOTE/SCREEN.PI").read_bytes()
            print("PASS suspended guest, logged retries and bridge timeout, recovered GEM, byte-exact screen")



if __name__=="__main__":
    ap=argparse.ArgumentParser(description=__doc__)
    for name in ("rom","accessory","bench","work"):
        ap.add_argument("--"+name,type=Path,required=True)
    ap.add_argument("--disk",type=Path,default=ROOT/"VSCTRL.ST")
    ap.add_argument("--floppy-accessory", action="store_true", help="boot from A: and exercise its installed GEMCTL.ACC with the mailbox on C:")
    ap.add_argument("--harddisk-launch", action="store_true", help="launch C:\\VSSTUDIO\\VSTUDIO.PRG")
    ap.add_argument("--upper-image", type=Path, help="launch the upper-RAM comparison twice from the selected drive")
    ap.add_argument("--relay", action="store_true", help="test the agent FIFO route")
    ap.add_argument("--debug-freeze", action="store_true", help="verify timeout evidence by suspending Hatari")
    ap.add_argument("--check-crash", action="store_true", help="exercise the read-only TOS crash query on the bench ROM")
    ap.add_argument("--check-selection", action="store_true", help="close and reopen the saved A: window and check two file highlights in ST Medium")
    ap.add_argument("--check-ramhold", action="store_true", help="verify the RAMHOLD diagnostic boot disk in Hatari")
    args = ap.parse_args()
    if args.check_selection and (not args.floppy_accessory or args.harddisk_launch):
        ap.error("--check-selection uses the saved A: window on the boot floppy")
    if args.debug_freeze and not args.relay:
        ap.error("--debug-freeze requires --relay")
    if args.check_ramhold and not (args.harddisk_launch and args.floppy_accessory):
        ap.error("--check-ramhold requires --harddisk-launch and --floppy-accessory")
    run(args)
