"""Read retained TOS exit records from a private relay log or drive-history stream."""
import argparse
import json
from pathlib import Path
import re


def decode(page):
    """The owner identifies the Pterm observation. A TOS record can be older."""
    if page.get("diag") != 2:
        raise ValueError("TOS records require a drive history page")
    calls, owners = page["calls"], page["pterm_owners"]
    if (len(calls) != 1 or len(calls[0]) != 2 or calls[0][1] != 0x44c or
            len(owners) != 1 or len(owners[0]) != 2 or owners[0][0] != 0):
        raise ValueError("record is missing its unique Pterm observation")
    seq, number = page["through"], page["tos"]["number"]
    ms, owner = calls[0][0], owners[0][1]
    for value, limit in ((seq, 64), (number, 64), (ms, 32), (owner, 32),
                         (page["after"], 64), (page["lost"], 64)):
        if type(value) is not int or not 0 <= value < (1 << limit):
            raise ValueError("invalid unsigned field in TOS record")
    start = page["after"] if page["after"] <= seq else 0
    if not 0 < number <= seq or start + page["lost"] + 1 != seq:
        raise ValueError("inconsistent TOS record sequence")
    encoded = page["tos"]["hex"]
    if not isinstance(encoded, str) or not re.fullmatch("12345678[0-9a-f]{208}", encoded):
        raise ValueError("expected one 108-byte TOS record")
    raw = bytes.fromhex(encoded)
    vector = raw[68]
    frame = raw[76:]
    detail = dict(drive_seq=seq, number=number, pico_ms=ms, observed_owner=f"{owner:08x}",
                  exception=vector)
    if vector in (2, 3):
        detail.update(access=frame[2:6].hex(), instruction=frame[6:8].hex())
        frame = frame[8:]
    detail.update(sr=frame[:2].hex(), pc=frame[2:6].hex())
    return detail, raw


def extract(path, out):
    if out:
        out.mkdir(mode=0o700, parents=True, exist_ok=False)
    count = 0
    with path.open() as log:
        for line_no, line in enumerate(log, 1):
            try:
                entry = json.loads(line)
                page = entry.get("message", entry)
                if not isinstance(page, dict) or "tos" not in page:
                    continue
                detail, data = decode(page)
            except (KeyError, TypeError, ValueError, AttributeError) as error:
                raise ValueError(f"{path} line {line_no}: {error}") from error
            detail["line"] = line_no
            if "utc" in entry:
                detail["received_utc"] = entry["utc"]
            if out:
                name = out / f"{line_no:08d}.bin"
                with name.open("xb") as archive:
                    archive.write(data)
                detail["archive"] = str(name)
            print(json.dumps(detail))
            count += 1
    return count


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--save", type=Path, help="create a new private directory for original records")
    args = parser.parse_args()
    if not extract(args.log, args.save):
        parser.exit(1, "No retained TOS records in this log.\n")
