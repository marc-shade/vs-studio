"""Compare two possible VBL vector reads with the captured CRC exception.

The scripts are Hatari debugger inputs for an isolated, disposable 1 MiB
Signal 6 guest. All three cases wait in the same two-byte loop until a real
VBL. No register, saved frame or clock is written. Both altered vectors
select existing RTS instructions in the measured ROM.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

from .check_idle_return import observed

VECTORS = {"base": 0xfc0634, "d14": 0xfc4634, "d0": 0xfd0634}


def scripts(work, case):
    vector = "$" + format(VECTORS[case], "x")
    changed = case != "base"

    def filename(label):
        return work.with_name(f"{work.name}-{label}.ini")

    def capture(label):
        return f"cpureg\nsavebin {work}/{label}.bin #0 #1048576\n"

    def step(label, where):
        return f"b {where} :once :trace :file {filename(label)}\n"

    patch = f"memwrite l $70 {vector}\nsavebin {work}/edited.bin #0 #1048576\n"
    tests = {
        "start": step("stage", "pc = $83770 && a1 = $fc21e6"),
        "stage": (capture("stage") + "memwrite w $83778 $60fe\n"
                  + step("crc", "pc = $83778 && a1 = $fc21e6")),
        "crc": (capture("crc") + (patch if changed else "")
                + step("vbl", f"pc = {vector} && a7 = $8823a")),
        "vbl": (capture("vbl") + "memwrite w $83778 $d080\n"
                + ("memwrite l $70 $fc0634\n" if changed else "")
                + capture("restored")
                + (step("save", "pc = $fa13ca") if changed else
                   step("return", "pc = $83778 && a1 = $fc21e6"))),
        "save" if changed else "return": capture("save" if changed else "return"),
    }
    return {filename(label): text for label, text in tests.items()}


def check(work, case, target):
    def snapshot(label):
        data = (work / (label+".bin")).read_bytes()
        if len(data) != 1 << 20:
            raise ValueError(f"short snapshot at {label}")
        if label != "save" and any(data[0x380:0x384]):
            raise ValueError(f"unexpected earlier exception at {label}")
        return data

    commands = scripts(work, case)
    for path, text in commands.items():
        if path.read_text() != text:
            raise ValueError(f"unexpected debugger commands in {path}")
    log = (work / "hatari.log").read_text()
    writes = [line[2:] for line in log.splitlines() if line.startswith("> memwrite ")]
    expected = [line for text in commands.values() for line in text.splitlines()
                if line.startswith("memwrite ")]
    if writes != expected or "Halt dialog" in log:
        raise ValueError("unconfirmed edits or halted guest")
    stage, crc = snapshot("stage"), snapshot("crc")
    vbl, restored = snapshot("vbl"), snapshot("restored")
    original = VECTORS["base"].to_bytes(4, "big")
    vector = VECTORS[case].to_bytes(4, "big")
    if (stage[0x83770:0x8377a] != bytes.fromhex("0280 0000 00ff d080 d080")
            or stage[0x70:0x74] != original or crc[0x70:0x74] != original
            or crc[0x83778:0x8377a] != bytes.fromhex("60fe")):
        raise ValueError("wrong CRC site, vector or timing loop")
    if (vbl[0x8823a:0x88240] != bytes.fromhex("230000083778")
            or vbl[0x70:0x74] != vector or vbl[0x83778:0x8377a] != bytes.fromhex("60fe")):
        raise ValueError("expected the real interrupted program to be at the CRC add")
    baseline = bytearray(vbl)
    baseline[0x70:0x74] = original
    baseline[0x83778:0x8377a] = stage[0x83778:0x8377a]
    if restored != baseline:
        raise ValueError("unrelated byte changed before the handler executed")
    if case == "base":
        image = snapshot("return")
        if (image[0x83778:0x8377a] != bytes.fromhex("d080") or image[0x70:0x74] != original
                or "00083778 d080" not in log or "00fc0634" not in log):
            raise ValueError("standard handler did not resume the original instruction")
        print("PASS unmodified vector, resumed CRC at $83778")
    else:
        expected = bytearray(crc)
        expected[0x70:0x74] = vector
        if (snapshot("edited") != expected or (VECTORS["base"] ^ VECTORS[case]).bit_count() != 1
                or f"{VECTORS[case]:08x} 4e75" not in log):
            raise ValueError("expected exactly one vector bit and a real RTS")
        frame = snapshot("save")[0x380:0x3ec]
        if frame != target:
            offsets = [i for i, (a, b) in enumerate(zip(frame, target, strict=True)) if a != b]
            raise ValueError(f"exception differs from #31 at {offsets}")
        print(f"REPRODUCED {case} via {VECTORS[case]:#x}, all 108 bytes match #31")
    rows = [json.loads(line) for line in (work/"events.jsonl").read_text().splitlines()]
    opens = []
    startup = 0
    for row in rows:
        if row["event"] != "sample":
            continue
        if "error" in row:
            if opens or row["error"] != "TimeoutError('no matching Drives diagnostic reply')":
                raise ValueError(f"unexpected diagnostic failure {row}")
            startup += 1
        else:
            opens.append(row["gem"]["opens"])
    print("Diagnostic timeouts before first Drives response", startup)
    if rows[-1]["event"] != "end" or len(opens) < 3 or not 0 < opens[-3] < opens[-2] < opens[-1]:
        raise ValueError("no evidence of subsequent GEM polling")
    print("Observed later poll counters", opens[-3:])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("work", "tos", "firmware", "incident"):
        parser.add_argument("--"+flag, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--case", choices=VECTORS, required=True)
    action = parser.add_mutually_exclusive_group(required=True)
    action.add_argument("--prepare", action="store_true")
    action.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if any(c.isspace() for c in str(args.work)):
        parser.error("Hatari command files require a path without spaces")
    firmware = args.firmware/"build"
    metadata = json.loads((firmware/"guest.json").read_text())
    if (sha256(args.tos.read_bytes()).hexdigest() !=
            "5003ba9cb0ff1af57163a1a2fbe78e61fa6a8781d9721917778eb1b608828b80"
            or metadata["guest_sha256"] !=
            "e2651ba85a68e285317baa17512d454380efa12aa9477006d02c5f91285f7a42"
            or sha256((firmware/"drives-emulator.mdfw").read_bytes()).hexdigest()
            != metadata["plugin_sha256"]):
        raise ValueError("requires the recorded ST ROM and Signal 6 guest")
    target = observed(args.incident, 31)
    if (len(target) != 108 or target[68] != 4
            or target[76:84].hex() != "2400230000083778"):
        raise ValueError("not the captured CRC exception")
    if args.prepare:
        if args.work.exists():
            raise FileExistsError(args.work)
        for path, text in scripts(args.work, args.case).items():
            with path.open("x") as stream:
                stream.write(text)
        print(str(args.work)+"-start.ini")
    else:
        check(args.work, args.case, target)


if __name__ == "__main__":
    main()
