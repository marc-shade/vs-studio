"""Check GEMDRIVE C: reads and writes using the TOS BIOS disk buffer.

Pass --plugin the build/drives-emulator.mdfw containing the guest under test.
Use a flash image configured for GEMDRIVE C: at /hd with empty floppy slots.
Each run copies that flash and creates a fresh emulated SD in --work. Requires
the EmuMD Hatari, a TOS 1.00 image, Python 3.11+ and the GNU m68k-linux-gnu tools.

On the original overnight USB plugin (SHA-256 2536e1006cd8...), Fread returned
512 correct bytes at $167a. Fclose replaced offsets 0..35 with the 36 bytes
at $fa250c in ROM4. The idle open replaced them with the bytes at $fa2656.
Fwrite returned 512, but its source and the closed host SD file both contained
the second ROM sequence at 0..35. result.json retains the exact byte changes.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys


HERE = Path(__file__).resolve().parent
SDK = HERE.parents[1] / "atari-runtime"
PAYLOAD = bytes(range(256)) * 2
STEPS = ("Fread", "Fclose", "idle Fopen", "Fsfirst", "Fsnext")
RECORD = struct.Struct(">i512s")
REPORT_BYTES = 8 + len(STEPS) * RECORD.size + 44 + 4 + 2 * RECORD.size + 4
STALE_COMMAND = b"previous request\r\n"


def build_probe(work, program):
    for src in (SDK / "crt0.S", HERE / "test_dskbuf.S"):
        subprocess.run(["m68k-linux-gnu-gcc", "-m68000", "-c", src, "-o", src.stem + ".o"],
                       cwd=work, check=True)
    subprocess.run(["m68k-linux-gnu-ld", "-T", SDK / "stimage.ld", "crt0.o",
                    "test_dskbuf.o", "-o", "probe.elf"], cwd=work, check=True)
    subprocess.run(["m68k-linux-gnu-objcopy", "-O", "binary", "probe.elf", "probe.bin"],
                   cwd=work, check=True)
    subprocess.run([sys.executable, SDK / "mkprg.py", "probe.elf", "probe.bin", program],
                   cwd=work, check=True)


def changes(before, after):
    """Return every differing byte, grouped into contiguous runs by offset."""
    runs = []
    offset = 0
    common = min(len(before), len(after))
    while offset < common:
        if before[offset] == after[offset]:
            offset += 1
            continue
        start = offset
        while offset < common and before[offset] != after[offset]:
            offset += 1
        runs.append(dict(offset=start, before=before[start:offset].hex(),
                         after=after[start:offset].hex()))
    if len(before) != len(after):
        runs.append(dict(offset=common, before=before[common:].hex(), after=after[common:].hex()))
    return runs


def evaluate(raw, destination):
    if len(raw) != REPORT_BYTES:
        raise ValueError(f"unexpected guest report length {len(raw)}")
    buffer, handle = struct.unpack_from(">Ii", raw)
    failures = []
    if not 0x800 <= buffer <= 0x100000 - len(PAYLOAD) or buffer % 2:
        failures.append(f"unexpected disk buffer pointer {buffer:#x}")
    if not 0 < handle <= 0x7fff:
        failures.append(f"fixture Fopen returned {handle}")
    offset = 8
    previous = None
    steps = {}
    for step, expected in zip(STEPS, (len(PAYLOAD), 0, -33, 0, -49)):
        result, snapshot = RECORD.unpack_from(raw, offset)
        offset += RECORD.size
        diff = changes(PAYLOAD, snapshot)
        steps[step] = dict(result=result, vs_file=diff)
        if previous is not None:
            steps[step]["vs_previous"] = changes(previous, snapshot)
        previous = snapshot
        if result != expected:
            failures.append(f"{step} returned {result}, expected {expected}")
        if diff:
            count = sum(len(item["after"]) // 2 for item in diff)
            failures.append(f"{step} buffer differs from file at {count} of 512 offsets")
        if step == "Fsfirst":
            dta = raw[offset:offset + 44]
            offset += len(dta)
            size, = struct.unpack_from(">I", dta, 26)
            name = dta[30:].split(b"\0", 1)[0].decode("ascii", errors="backslashreplace")
            steps[step].update(name=name, size=size)
            if name != "KNOWN.BIN" or size != len(PAYLOAD):
                failures.append(f"Fsfirst DTA returned {name!r} with size {size}")
    created, = struct.unpack_from(">i", raw, offset)
    _, seeded = RECORD.unpack_from(raw, offset + 4)
    written, after_write = RECORD.unpack_from(raw, offset + 4 + RECORD.size)
    closed, = struct.unpack_from(">i", raw, offset + 4 + 2 * RECORD.size)
    stored = destination.read_bytes() if destination.is_file() else b""
    write = dict(fcreate=created, fwrite=written, fclose=closed, host_size=len(stored),
                 seed_vs_file=changes(PAYLOAD, seeded), source_changes=changes(seeded, after_write),
                 host_vs_file=changes(PAYLOAD, stored),
                 expected_sha256=hashlib.sha256(PAYLOAD).hexdigest(),
                 host_sha256=hashlib.sha256(stored).hexdigest() if destination.is_file() else None)
    if not 0 < created <= 0x7fff or written != len(PAYLOAD) or closed != 0:
        failures.append(f"Fcreate={created} Fwrite={written} Fclose={closed}")
    if seeded != PAYLOAD:
        failures.append("pre-Fwrite buffer differs from the expected input")
    if after_write != seeded:
        failures.append("Fwrite changed its source buffer")
    if stored != PAYLOAD:
        failures.append("host SD file differs from the expected Fwrite input")
    return dict(dskbufp=hex(buffer), fopen=handle, steps=steps, write=write, failures=failures)


def run(args):
    work = args.work
    work.mkdir(mode=0o700, parents=True, exist_ok=False)
    flash = work / "flash.bin"
    shutil.copyfile(args.flash, flash)
    sd = work / "sd"
    drive = sd / "hd"
    auto = drive / "AUTO"
    auto.mkdir(parents=True)
    (sd / "floppies").mkdir()
    (drive / "PROBE").mkdir()
    (drive / "PROBE/KNOWN.BIN").write_bytes(PAYLOAD)
    (drive / "REMOTE").mkdir()
    # No pending command. A real stale file distinguishes the idle mailbox
    # result from an ordinary open failing because its file is missing.
    mailbox = drive / "REMOTE/CMD.TXT"
    mailbox.write_bytes(STALE_COMMAND)
    program = auto / "DSKBUF.PRG"
    build_probe(work, program)

    home = work / "home"
    home.mkdir()
    (work / "observe.ini").write_text("b d6 = $44534b42 :once :trace :file export.ini\n")
    (work / "export.ini").write_text(f"savebin guest-report.bin a0 #{REPORT_BYTES}\nquit\n")
    argv = [args.hatari, "--machine", "st", "--tos", args.tos, "--memsize", "1",
            "--harddrive", "none", "--disk-a", "none", "--disk-b", "none",
            "--monitor", "rgb", "--sound", "off", "--confirm-quit", "off",
            "--md-sd", sd, "--md-firmware", args.plugin, "--md-option", f"flash={flash}",
            "--benchmark", "--run-vbls", "3600", "--parse", "observe.ini"]
    env = dict(os.environ, HOME=str(home), XDG_CONFIG_HOME=str(home / "config"),
               SDL_VIDEODRIVER="dummy", SDL_AUDIODRIVER="dummy",
               EMU_ROM4_DUMP=str(work / "rom4.bin"))
    # No control requests or accessory polls during observation.
    env.pop("VS_EMUMD_PTY", None)
    env.pop("VS_EMUMD_STALL_FILE", None)
    with (work / "hatari.log").open("w") as log:
        subprocess.run(argv, cwd=work, env=env, stdout=log, stderr=subprocess.STDOUT,
                       timeout=90, check=True)
    output = work / "guest-report.bin"
    if not output.is_file():
        raise RuntimeError(f"guest did not reach the final snapshot; see {work / 'hatari.log'}")
    report = evaluate(output.read_bytes(), drive / "PROBE/WRITTEN.OUT")
    if not mailbox.is_file() or mailbox.read_bytes() != STALE_COMMAND:
        report["failures"].append("stale command file missing or changed")
    report["inputs"] = {}
    inputs = dict(hatari=args.hatari, tos=args.tos, plugin=args.plugin, flash=args.flash,
                  probe=program)
    for key, path in inputs.items():
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        report["inputs"][key] = dict(path=str(path), sha256=digest)
    evidence = work / "result.json"
    evidence.write_text(json.dumps(report, indent=2) + "\n")
    print(f"_dskbufp={report['dskbufp']} Fopen={report['fopen']}  {evidence}")
    for step, row in report["steps"].items():
        print(f"{step}: {row['result']}", end="")
        if step == "Fsfirst":
            print(f" {row['name']} ({row['size']} bytes)", end="")
        print()
    write = report["write"]
    print(f"Fcreate={write['fcreate']} Fwrite={write['fwrite']} Fclose={write['fclose']}"
          f" host file {write['host_size']} bytes")
    if report["failures"]:
        for reason in report["failures"]:
            print("FAIL", reason)
        return 1
    print("PASS all 512 bytes survived Fclose, the idle open, Fsfirst and Fsnext")
    print("PASS Fwrite preserved all 512 source bytes and stored all 512 on the SD")
    return 0


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("hatari", "tos", "plugin", "flash", "work"):
        parser.add_argument("--" + key, type=lambda value: Path(value).resolve(), required=True)
    args = parser.parse_args()
    try:
        sys.exit(run(args))
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        parser.exit(2, f"INCOMPLETE {error}\n")
