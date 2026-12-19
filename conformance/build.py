#!/usr/bin/python3
"""Record the Atari program's MIDI behaviour for the Linux port to match.

Compiles the unchanged Atari C sources with harness.c, runs scripts.json and
writes expected.json. With --check, compares instead and exits 1 on a difference.

Gaps / not covered: 68000 code generation, real MIDI timing, launch reads,
retries, and drawing. Those are outside what the two ports have to share.
"""
import argparse
import difflib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(ROOT))
from fx_catalog import build_resource  # noqa: E402
SOURCES = ["console", "engine", "sysex", "song", "routing", "takes", "audio", "fx", "identity", "joystick"]


def compile_harness(folder):
    flags = ["gcc", "-std=gnu11", "-O1", "-fwrapv", "-w"]
    objects = []
    for name in SOURCES:
        obj = folder / f"{name}.o"
        subprocess.run([*flags, "-Dmain=atari_main", "-c", ROOT / f"studio_{name}.c", "-o", obj], check=True)
        objects.append(obj)
    program = folder / "harness"
    subprocess.run([*flags, "-Wall", HERE / "harness.c", *objects, "-o", program], check=True)
    return program


def expand(step):
    """"dt1 DEVICE BLOCK BANK OFFSET DATA..." is a recorder reply with its checksum."""
    words = step.split()
    if words[0] != "dt1":
        return step
    data = bytes.fromhex("".join(words[1:]))
    body = data[1:]
    frame = bytes((0xF0, 0x41, data[0], 0, 0x0E, 0x12)) + body + bytes((-sum(body) & 127, 0xF7))
    return "rx " + frame.hex(" ").upper()


def run(program, folder, script):
    """A script with "set" clicks one strip setting; the port gets that instead.
    One with "routes" saves or restores these switches, one number for each bus.
    One with "command" does what the port's command of that name does."""
    steps = [expand(s) for s in script["steps"]]
    work = folder / "work"
    work.mkdir(exist_ok=True)
    (work / "VSTUDIO.RSC").write_bytes(build_resource())
    out = subprocess.run([program], input="\n".join([*steps, "dump"]) + "\n", text=True,
                         cwd=work, capture_output=True, timeout=10)
    if out.returncode:
        sys.exit(f"{script['name']}: harness exit {out.returncode} {out.stderr}")
    result = {"name": script["name"], "steps": steps, "sent": [], "state": {}}
    result.update((key, script[key]) for key in ("set", "routes", "command") if key in script)
    for line in out.stdout.splitlines():
        key, _, rest = line.partition(" ")
        if key == "sent":
            result["sent"].append(rest)
        elif key == "file":
            result["file"] = rest
        elif key == "notice":
            result.setdefault("notices", []).append(rest)
        elif key in ("mixer", "meter"):
            *where, value = rest.split()
            result["state"].setdefault(key, {})["/".join(where)] = int(value)
        else:
            numbers = [int(n) for n in rest.split()]
            result["state"][key] = numbers[0] if len(numbers) == 1 else numbers
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true", help="compare with the committed file")
    parser.add_argument("--expected", type=Path, default=HERE / "expected.json")
    args = parser.parse_args()
    scripts = json.loads((HERE / "scripts.json").read_text())
    names = [s["name"] for s in scripts]
    if len(set(names)) != len(names):
        sys.exit("scripts.json has a repeated name")
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        program = compile_harness(folder)
        results = [run(program, folder, s) for s in scripts]
    text = "[\n" + ",\n".join(json.dumps(r) for r in results) + "\n]\n"
    if not args.check:
        args.expected.write_text(text)
        print(f"{len(results)} operations written to {args.expected}")
        return
    old = args.expected.read_text()
    if old != text:
        sys.stdout.writelines(difflib.unified_diff(
            old.splitlines(True), text.splitlines(True), "expected.json", "Atari sources now", n=0))
        sys.exit(1)
    print(f"{len(results)} operations match the Atari sources")


if __name__ == "__main__":
    main()
