"""Hold the private GEM desktop idle after the two captured status requests.

During the quiet window request only the Pico's own diagnostics. No RC1
batches, simulated clicks, or faults are delivered to the guest. Check the
entire drive history, including gaps, before resuming GEM over both links.
"""
import argparse
import json
from pathlib import Path
import time

from ..gem_control import Desktop
from .check_accessory_pc import send
from .check_wait_copy import last_queries
from .gem_cycle import sample
from .private_guest import boot


def run(args):
    commands = last_queries(args.incident)
    with boot(args, lambda root: root.is_dir()) as (usb, wifi, codec):
        desks = {"wifi_tx": Desktop(wifi, codec), "usb_tx": Desktop(usb, codec)}
        for (token, (source, data)), link in zip(commands, desks, strict=True):
            if source != link or data != codec.make_batch(token[:8], int(token[8:], 16), ["crash"]):
                raise ValueError("expected the final two recorded read-only crash queries")
            if send(desks[link], codec, token, "crash")["crash"]["present"]:
                raise ValueError("saved exception before the quiet window")
        time.sleep(1.5)
        with (args.work / "quiet.jsonl").open("x", buffering=1) as events:
            start = time.monotonic()

            def note(event, **fields):
                row = dict(event=event, elapsed=time.monotonic()-start, **fields)
                events.write(json.dumps(row, separators=(",", ":"))+"\n")

            head = sample(usb, {"diag": 1})
            cursor = origin = head["drive_seq"]
            opens = head["gem"]["polls"]["opens"]
            note("begin", after=origin, opens=opens, seconds=args.seconds)
            last = None
            longest = 0
            while True:
                time.sleep(2)
                head = sample(usb, {"diag": 1})
                stop = head["drive_seq"]
                if stop <= cursor:
                    raise ValueError(f"GEM stalled or restarted at {cursor} -> {stop}")
                while cursor < stop:
                    page = sample(usb, {"diag": 2, "after": cursor})
                    note("history", page=page)
                    if (page["lost"] or not page["calls"] or page.get("tos")
                            or page["pterm_owners"] or page.get("frames")
                            or page["through"] != cursor + len(page["calls"])):
                        raise ValueError(f"incomplete trace or unexpected event at {cursor}")
                    for stamp, op in page["calls"]:
                        if op != 0x43d:
                            raise ValueError(f"unexpected drive command {op:#x} at {cursor}")
                        if last is not None:
                            if stamp < last or stamp - last > 2000:
                                raise ValueError(f"GEM poll timer jumped {last} -> {stamp}")
                            longest = max(longest, stamp - last)
                        last = stamp
                    cursor = page["through"]
                delta = head["gem"]["polls"]["opens"] - opens
                if abs(delta - (stop-origin)) > 1:
                    raise ValueError("accessory opens and drive history disagree")
                note("progress", after=cursor, polls=cursor-origin, gap_ms=longest)
                if time.monotonic() >= start + args.seconds:
                    break
            for link, desk in desks.items():
                if desk.send(["crash"])[1]["crash"] != {"present": False}:
                    raise ValueError(f"exception after idle over {link}")
                note("reply", link=link)
            note("pass", polls=cursor-origin, gap_ms=longest)
            print(f"PASS {cursor-origin} consecutive GEM opens in at least {args.seconds} s, "
                  f"largest guest interval {longest} ms. Both links replied without a TOS exception.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "incident"):
        parser.add_argument("--"+field, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--seconds", type=int, required=True)
    opts = parser.parse_args()
    if opts.seconds < 4:
        parser.error("allow at least two two-second intervals")
    run(opts)
