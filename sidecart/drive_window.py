"""Summarize an inclusive range of Pico drive sequence numbers from a frozen log.

This tool never contacts the bench. It accepts private relay logs, raw diagnostic
pages or captured emulator history in JSON Lines. It rejects a gap, duplicate
sequence or change of relay inside the range. A Pterm report alone does not
prove a process exited. TOS records can outlive the program that caused them.
"""
import argparse
from collections import Counter
import json
from pathlib import Path
import sys

from .tos_records import decode as decode_tos
from .trap_records import decode as decode_frames, unsigned

OPEN = 0x43d
EXIT = 0x44c


def entries(page):
    after, through = (unsigned(page[key], 64) for key in ("after", "through"))
    if unsigned(page["lost"], 64) or not isinstance(page["calls"], list):
        raise ValueError("lost or malformed history page")
    calls = page["calls"]
    if len(calls) > 12 or after + len(calls) != through:
        raise ValueError("drive sequence disagrees with call count")
    frames = {r["seq"]: r for r in decode_frames(page)} if "frames" in page else {}
    if "tos" in page:
        decode_tos(page)
    owners = {}
    for offset, owner in page["pterm_owners"]:
        if (unsigned(offset, 8) >= len(calls) or offset in owners or calls[offset][1] != EXIT):
            raise ValueError("incorrect Pterm offset")
        owners[offset] = unsigned(owner, 32)
    for index, (stamp, code) in enumerate(calls):
        seq = after + index + 1
        yield (seq, unsigned(stamp, 32), unsigned(code, 16), owners.get(index),
               frames.get(seq), page.get("tos", {}).get("number"))


def summarize(path, first, last):
    if not 1 <= first <= last:
        raise ValueError("expected positive first and last sequence numbers")
    codes, owners, events = Counter(), Counter(), Counter()
    source = begin = end = previous = None
    cursor = first
    clients = run = longest = gap = 0
    first_tos = last_tos = None
    count_tos = 0
    with path.open() as stream:
        for line, text in enumerate(stream, 1):
            if not text.strip():
                continue
            try:
                row = json.loads(text)
                if cursor > first and row.get("event") == "client_rx":
                    clients += 1
                if row.get("event") not in (None, "reply", "history"):
                    continue
                page = row.get("message", row.get("page", row))
                if not isinstance(page, dict) or page.get("diag") != 2:
                    continue
                if cursor == first and unsigned(page["through"], 64) < first:
                    continue
                identity = row.get("session")
                if cursor != first and (identity != source or page["after"] != cursor - 1):
                    raise ValueError("changed relay, missing page or overlapping range")
                for seq, stamp, code, owner, frame, tos in entries(page):
                    if seq < first:
                        continue
                    if seq != cursor:
                        raise ValueError(f"expected {cursor}, found {seq}")
                    if seq == first:
                        source, begin = identity, row.get("utc")
                    end = row.get("utc")
                    if previous is not None:
                        step = (stamp - previous) & 0xffffffff
                        if step >= 0x80000000:
                            raise ValueError("ambiguous or backwards Pico timestamp")
                        gap = max(gap, step)
                    previous = stamp
                    codes[f"{code:04x}"] += 1
                    if code == EXIT:
                        owners["unknown" if owner is None else f"{owner:08x}"] += 1
                        run += 1
                        longest = max(longest, run)
                    else:
                        run = 0
                    if frame:
                        events[frame["event"]] += 1
                    if tos is not None:
                        count_tos += 1
                        if first_tos is None:
                            first_tos = tos
                        last_tos = tos
                    cursor += 1
                    if seq == last:
                        break
            except (ValueError, KeyError, IndexError, TypeError, AttributeError) as exc:
                raise ValueError(f"{path.name} line {line}: {exc}") from exc
            if cursor > last:
                break
    if cursor <= last:
        raise ValueError(f"missing drive sequence {cursor}")
    return dict(first=first, last=last, calls=cursor-first, codes=dict(codes),
                exit_owners=dict(owners), longest_exit_run=longest, frames=dict(events),
                records=count_tos, first_record=first_tos, last_record=last_tos,
                max_step_ms=gap, first_page_utc=begin, last_page_utc=end,
                client_inputs_between_pages=clients if source is not None else None)


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("log", type=Path)
    cli.add_argument("first", type=int)
    cli.add_argument("last", type=int)
    cli.add_argument("--opens-only", action="store_true", help="fail unless every drive call is Fopen")
    args = cli.parse_args()
    try:
        report = summarize(args.log, args.first, args.last)
    except (OSError, ValueError) as exc:
        cli.exit(2, f"{exc}\n")
    print(json.dumps(report, sort_keys=True))
    if args.opens_only and report["codes"] != {f"{OPEN:04x}": report["calls"]}:
        cli.exit(1, "drive activity included calls other than Fopen\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
