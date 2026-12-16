"""Extract GEMDOS frame observations without including commands or screen data."""
import argparse
import json
from pathlib import Path

KINDS = {1: "termination", 2: "dispatch_recovered", 3: "dispatch_refused", 4: "status_restored"}
OPEN_KINDS = {5: "open_args_selected", 6: "open_args_refused"}
ALL_KINDS = KINDS | OPEN_KINDS
EXITS = {0, 0x31, 0x4c}


def unsigned(value, bits):
    if type(value) is not int or not 0 <= value < 1 << bits:
        raise ValueError(f"invalid unsigned {bits}-bit field")
    return value


def decode(page):
    if page["diag"] != 2:
        raise ValueError("unexpected diagnostic type")
    after, lost, through = (unsigned(page[k], 64) for k in ("after", "lost", "through"))
    calls = page["calls"]
    if not isinstance(calls, list) or not 1 <= len(calls) <= 12:
        raise ValueError("missing or oversized history page")
    if (after if after <= through else 0) + lost + len(calls) != through:
        raise ValueError("sequence and drive history disagree")
    for stamp, op in calls:
        unsigned(stamp, 32)
        unsigned(op, 16)
    owners = {}
    for i, owner in page["pterm_owners"]:
        if unsigned(i, 8) >= len(calls) or calls[i][1] != 0x44c or i in owners:
            raise ValueError("invalid Pterm owner offset")
        owners[i] = unsigned(owner, 32)
    seen = -1
    result = []
    for i, kind, pc, sr, op, address in page["frames"]:
        if not seen < unsigned(i, 8) < len(calls) or unsigned(kind, 8) not in ALL_KINDS:
            raise ValueError("unexpected frame kind or offset")
        seen = i
        unsigned(pc, 32)
        unsigned(sr, 16)
        unsigned(op, 16)
        unsigned(address, 32)
        ms, call = calls[i]
        if (kind == 1 and (i not in owners or op not in EXITS)
                or kind != 1 and call != 0x482
                or kind == 2 and (op > 0x57 or op in EXITS)
                or kind == 4 and (sr, op) != (0x8300, 0x3d)
                or kind == 5 and ((sr, op) != (0x0300, 0x3d) or address & 1 or not 0x800 <= address <= 0xffff8)
                or kind == 6 and op != 0xffff):
            raise ValueError("frame disagrees with captured command")
        entry = dict(seq=through-len(calls)+i+1, ms=ms, event=ALL_KINDS[kind],
                     pc=f"{pc:08x}", sr=f"{sr:04x}", op=f"{op:04x}", lost_before_page=lost)
        if kind == 1:
            entry["owner"] = f"{owners[i]:08x}"
        entry["saved_sr_address" if kind == 4 else "argument_address"] = f"{address:08x}"
        result.append(entry)
    if not result:
        raise ValueError("empty frames field")
    return result


def pages(stream):
    for line, text in enumerate(stream, 1):
        if not text.strip():
            continue
        if text.lstrip().startswith("["):
            entries = json.loads(text+stream.read())
            if not isinstance(entries, list):
                raise ValueError("expected a list of history pages")
            for i, page in enumerate(entries, 1):
                yield "page", i, page
            return
        yield "line", line, json.loads(text)


def extract(path):
    with path.open() as stream:
        for label, i, row in pages(stream):
            try:
                page = row.get("message", row.get("page", row))
                if not isinstance(page, dict) or "frames" not in page:
                    continue
                for detail in decode(page):
                    detail[label] = i
                    if "utc" in row:
                        detail["received_utc"] = row["utc"]
                    yield detail
            except (KeyError, TypeError, ValueError, AttributeError) as exc:
                raise ValueError(f"{path} {label} {i}: {exc}") from exc


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    opts = parser.parse_args()
    count = 0
    for record in extract(opts.log):
        print(json.dumps(record))
        count += 1
    if not count:
        parser.exit(1, "No retained GEMDOS frames in this log.\n")
