"""Boot a private TOS floppy, raise a 68000 exception and check its archived bytes."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import struct
import time

from sidecart.linux.gem_cycle import hatari_command


def until(check, description):
    end = time.monotonic() + 30
    while time.monotonic() < end:
        if check():
            return
        time.sleep(.1)
    raise TimeoutError(description)


def run(hatari, tos, source, work, fault, prior_record):
    work.mkdir(mode=0o700, exist_ok=False)
    disk = work / "test.st"
    shutil.copyfile(source, disk)
    # The second AUTO program is present only on the test copy. It consumes
    # a one-shot flag, then triggers the selected exception in its own TOS process.
    instruction, vector = {"illegal": ("illegal", 4),
                           "address": ("move.w 0x38001,%d0", 3),
                           "bus": ("move.w 0xfffffe,%d0", 2)}[fault]
    (work / "once.S").write_text(rf"""
        .text
        pea     flag(%pc)
        move.w  #0x41,-(%sp)
        trap    #1
        addq.l  #6,%sp
        tst.l   %d0
        bmi.s   finish
        {instruction}
finish: clr.w   -(%sp)
        trap    #1
flag:   .asciz  "A:\\ONCE.FLG"
""")
    subprocess.run(["m68k-linux-gnu-as", "-m68000", "once.S", "-o", "once.o"], cwd=work, check=True)
    subprocess.run(["m68k-linux-gnu-objcopy", "-j", ".text", "-O", "binary", "once.o", "once.bin"],
                   cwd=work, check=True)
    code = (work / "once.bin").read_bytes()
    (work / "ONCE.PRG").write_bytes(struct.pack(">H6IH", 0x601a, len(code), 0, 0, 0, 0, 0, 1) + code)
    (work / "ONCE.FLG").touch()
    for name, dest in (("ONCE.PRG", "::AUTO/ONCE.PRG"), ("ONCE.FLG", "::ONCE.FLG")):
        subprocess.run(["mcopy", "-i", disk, work / name, dest], check=True)
    archived_name = "CRASH000.BIN"
    existing = {}
    if prior_record:
        previous = prior_record.read_bytes()
        if len(previous) != 108 or previous[:4] != bytes.fromhex("12345678") or previous[68] == vector:
            raise ValueError("supply a 108-byte TOS record from a different exception")
        existing = {"CRASH000.BIN": previous, "CRASH001.TMP": previous[:37]}
        for name, data in existing.items():
            (work / name).write_bytes(data)
            subprocess.run(["mcopy", "-i", disk, work / name, "::" + name], check=True)
        archived_name = "CRASH002.BIN"
    fifo = work / "fifo"
    trace = work / "gemdos.log"
    snapshot = work / "original.bin"
    env = dict(os.environ, HOME=str(work), XDG_CONFIG_HOME=str(work / "config"),
               SDL_AUDIODRIVER="dummy", SDL_VIDEODRIVER="dummy")
    with (work / "hatari.log").open("w") as log:
        machine = subprocess.Popen([hatari, "--machine", "st", "--memsize", "1", "--tos", tos,
            "--monitor", "rgb", "--disk-a", disk, "--protect-floppy", "off", "--fast-forward", "on",
            "--sound", "off", "--confirm-quit", "off", "--cmd-fifo", fifo,
            "--trace", "gemdos", "--trace-file", trace], env=env, cwd=work,
            stdout=log, stderr=subprocess.STDOUT)
        def gemdos():
            return trace.read_bytes() if trace.exists() else b""
        try:
            until(lambda: b"Pterm(0)" in gemdos(), "AUTO did not complete a fresh boot")
            if b"CRASH000" in gemdos():
                raise RuntimeError("fresh boot touched the crash archive")
            def recorded():
                hatari_command(fifo, "hatari-debug savebin original.bin $380 #108")
                time.sleep(.12)
                data = snapshot.read_bytes() if snapshot.exists() else b""
                return len(data) == 108 and data[:4] == bytes.fromhex("12345678") and data[68] == vector
            until(recorded, f"TOS did not record vector {vector}")
            for index in range(2):
                mark = len(gemdos())
                hatari_command(fifo, "hatari-shortcut warmreset")
                until(lambda: archived_name.encode() in gemdos()[mark:] and
                      b"Pterm(0)" in gemdos()[mark:].split(archived_name.encode(), 1)[1],
                      f"AUTO did not archive or recognize the record after warm reset {index + 1}")
            hatari_command(fifo, "hatari-shortcut quit")
            if machine.wait(timeout=10):
                raise RuntimeError("Hatari exited with an error")
        finally:
            if machine.poll() is None:
                machine.terminate()
                machine.wait(timeout=10)
    files = subprocess.check_output(["mdir", "-b", "-i", disk, "::CRASH*"]).splitlines()
    wanted = {("::/" + name).encode() for name in (*existing, archived_name)}
    if set(files) != wanted:
        raise RuntimeError(f"unexpected crash archive {files!r}")
    for name, data in existing.items():
        if subprocess.check_output(["mtype", "-i", disk, "::" + name]) != data:
            raise RuntimeError(f"changed pre-existing evidence in {name}")
    subprocess.run(["mcopy", "-i", disk, "::" + archived_name, work / "archived.bin"], check=True)
    if (work / "archived.bin").read_bytes() != snapshot.read_bytes():
        raise RuntimeError("recovered record differs from the debugger snapshot")
    if existing:
        print("PASS retained the earlier crash and partial write, saved new record in CRASH002.BIN")
    print(f"PASS clean cold boot, TOS vector {vector}, warm-reset archive matched all 108 bytes, second reset preserved one copy")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "source", "work"):
        parser.add_argument(name, type=lambda value: Path(value).resolve())
    parser.add_argument("--fault", choices=("bus", "address", "illegal"), default="illegal")
    parser.add_argument("--prior-record", type=Path, help="exercise distinct records and an interrupted write")
    args = parser.parse_args()
    run(**vars(args))
