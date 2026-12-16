"""Check production Wi-Fi keepalives without sending actions to an idle GEM.

The USB tap drains all drive history. The Wi-Fi relay owns the TLS socket.
Keep the direct-socket negative control in check_gem_quiet separate.
"""
import argparse
from contextlib import ExitStack
import json
import multiprocessing
from pathlib import Path
import time

from ..gem_control import Desktop
from ..ports import client
from ..relay import SUMMARY, WIFI_KEEPALIVE, WIFI_PROBE_TIMEOUT
from .check_accessory_pc import send
from .check_paired_reconnect import run_wifi
from .check_signal import stop_relay
from .check_wait_copy import last_queries
from .gem_cycle import sample
from .private_guest import boot
from .test_supervision import wait_for


def audit(work, begin_ns, end_ns):
    # Read complete records only after closing the relay. Reject a reconnect
    # that would conceal failure to maintain the original connection.
    events = [json.loads(line) for line in (work/"radio.jsonl").read_text().splitlines()]
    bad = [r["event"] for r in events if r["event"] in {
        "wifi_lost", "wifi_reconnected", "wifi_retry", "wifi_probe", "wifi_unresponsive",
        "client_output_dropped", "client_request_rejected", "invalid_reply", "awaiting_reply"}]
    if bad:
        raise ValueError(f"Wi-Fi link had an interruption: {bad}")
    quiet = [r for r in events if begin_ns <= r["mono_ns"] <= end_ns]
    if any(r["event"] == "client_rx" for r in quiet):
        raise ValueError("client input during the quiet window")
    pending = None
    times = [begin_ns]
    for row in quiet:
        if row["event"] == "wifi_tx":
            if bytes.fromhex(row["hex"]) != SUMMARY or pending is not None:
                raise ValueError("extra or overlapping radio traffic")
            pending = row["mono_ns"]
            times.append(pending)
        if row["event"] == "reply":
            if (pending is None or row["message"].get("diag") != 1 or
                    row["mono_ns"]-pending > WIFI_PROBE_TIMEOUT*10**9):
                raise ValueError("unsolicited or late radio reply")
            pending = None
    if pending is not None:
        # The last keepalive may have been in flight at the end marker.
        reply = next(r for r in events if r["mono_ns"] > end_ns and r["event"] == "reply")
        if reply["message"].get("diag") != 1 or reply["mono_ns"]-pending > WIFI_PROBE_TIMEOUT*10**9:
            raise ValueError("missing last keepalive response")
    longest = max(b-a for a, b in zip(times, times[1:]+[end_ns]))
    if len(times) < 3 or longest > (WIFI_KEEPALIVE + 2)*10**9:
        raise ValueError(f"keepalive gap {longest} ns")
    return len(times)-1, longest/1e9


def observe(usb, seconds, note):
    stats = sample(usb, {"diag": 1})
    start = time.monotonic_ns()
    cursor = origin = stats["drive_seq"]
    opens = stats["gem"]["polls"]["opens"]
    last, gap = None, 0
    note("begin", ns=start, after=origin, opens=opens, seconds=seconds)
    while True:
        time.sleep(2)
        stats = sample(usb, {"diag": 1})
        stop = stats["drive_seq"]
        if stop <= cursor:
            raise ValueError(f"GEM stopped polling at {cursor} -> {stop}")
        while cursor < stop:
            page = sample(usb, {"diag": 2, "after": cursor})
            note("history", page=page)
            if (page["lost"] or not page["calls"] or page.get("tos") or
                    page["pterm_owners"] or page.get("frames") or
                    page["through"] != cursor + len(page["calls"])):
                raise ValueError(f"history gap or unexpected record at {cursor}")
            for ms, op in page["calls"]:
                if op != 0x43d or last is not None and not 0 <= ms-last <= 2000:
                    raise ValueError(f"unexpected operation or poll interval at {cursor}")
                if last is not None:
                    gap = max(gap, ms-last)
                last = ms
            cursor = page["through"]
        if abs(stats["gem"]["polls"]["opens"] - opens - (stop-origin)) > 1:
            raise ValueError("drive trace differs from accessory counter")
        end = time.monotonic_ns()
        note("progress", elapsed=(end-start)/1e9, polls=cursor-origin, gap_ms=gap, after=cursor)
        if end-start >= seconds*10**9:
            return start, end, cursor-origin, gap


def run(args):
    queries = last_queries(args.incident)
    work = args.work
    with boot(args, lambda root: (root/"GEMCTL.ACC").stat()) as (usb, tls, codec), \
            (work/"quiet.jsonl").open("x", buffering=1) as stream:
        def note(event, **fields):
            stream.write(json.dumps(dict(event=event, **fields), separators=(",", ":"))+"\n")

        with ExitStack() as stack:
            relay = multiprocessing.get_context("fork").Process(target=run_wifi, args=(tls, work))
            relay.start()
            stack.callback(stop_relay, relay)
            tls.close()
            link = work/"link"
            wait_for(lambda: (link/"output").is_fifo(), 6, "relay did not open")
            with client(link) as pipes:
                desks = {"wifi_tx": Desktop(pipes, codec), "usb_tx": Desktop(usb, codec)}
                for (token, (source, data)), name in zip(queries, desks, strict=True):
                    expected = codec.make_batch(token[:8], int(token[8:], 16), ["crash"])
                    if name != source or expected != data:
                        raise ValueError("expected the two captured read-only queries")
                    if send(desks[name], codec, token, "crash")["crash"] != {"present": False}:
                        raise ValueError(f"preexisting exception on {name}")
                time.sleep(1.5)
                begin, end, polls, gap = observe(usb, args.seconds, note)
                note("end", ns=end)
                for name, desk in desks.items():
                    token, ack = desk.send(["crash"])
                    note("reply", link=name, token=token, ack=ack)
                    if ack["crash"] != {"present": False}:
                        raise ValueError(f"TOS exception via {name}")
                # A distinct action and cross-link read exclude cached replies.
                for name, commands in (("wifi_tx", ["move 400 127"]), ("usb_tx", ["hello"])):
                    token, ack = desks[name].send(commands)
                    note("position", link=name, token=token, ack=ack)
                    if (ack["x"], ack["y"], ack["rez"]) != (400, 127, 1):
                        raise ValueError(f"pointer position differs on {name}")
        probes, interval = audit(work, begin, end)
        note("pass", probes=probes, max_seconds=interval, polls=polls, gap_ms=gap)
        print(f"PASS {polls} consecutive opens, largest interval {gap} ms, "
              f"{probes} keepalives (max {interval:.3f} s), both links, no saved fault, "
              "Wi-Fi move read back over USB")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("work", "tos", "firmware", "seed", "drive", "disk", "bench", "hatari", "incident"):
        parser.add_argument("--"+flag, type=lambda s: Path(s).resolve(), required=True)
    parser.add_argument("--seconds", type=int, required=True)
    opts = parser.parse_args()
    if opts.seconds < 2*WIFI_KEEPALIVE+5:
        parser.error("allow two whole Wi-Fi keepalive intervals plus five seconds")
    run(opts)
