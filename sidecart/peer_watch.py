"""Observe the Linux relay supervisor from a second machine over existing SSH."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import shlex
import subprocess
import time

from .supervise import atomic_json, notify, utc


def check(host, status_file, timeout):
    # Evaluate freshness from changes seen by this observer. Comparing monotonic
    # timestamps from two hosts or UTC clocks would introduce clock skew.
    cmd = ["ssh", "-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
           "-o", "ConnectTimeout=" + str(timeout), "--", host, "cat -- " + shlex.quote(status_file)]
    try:
        result = subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return None, "ssh_timeout"
    if result.returncode == 255:
        return None, "ssh_unavailable"
    if result.returncode:
        return None, "status_unavailable"
    try:
        msg = json.loads(result.stdout)
        if isinstance(msg, dict) and type(msg.get("mono_ns")) is int and isinstance(msg.get("state"), str):
            return msg, None
    except (ValueError, UnicodeError, RecursionError):
        return None, "invalid_status"
    return None, "invalid_status"


def run(args):
    args.state.mkdir(mode=0o700, parents=True, exist_ok=True)
    if args.state.stat().st_uid != os.geteuid() or args.state.stat().st_mode & 0o077:
        raise PermissionError("use a private peer observer directory")
    with (args.state / "peer.lock").open("a") as lock, (args.state / "events.jsonl").open("a") as events:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        previous = last_stamp = None
        changed = time.monotonic()
        advancing = False
        while True:
            msg, error = check(args.host, args.status_file, args.timeout)
            now = time.monotonic()
            if msg:
                stamp = msg["mono_ns"]
                if last_stamp != stamp:
                    # The first sample could be a stale file after a host restart.
                    advancing = last_stamp is not None and stamp > last_stamp
                    changed = now
                    last_stamp = stamp
                if now - changed > args.stale:
                    state = "linux_observer_stalled"
                elif advancing:
                    state = "observing"
                else:
                    state = "awaiting_progress"
            else:
                state = error
                last_stamp = None
                advancing = False
            report = dict(utc=utc(), state=state, host=args.host, supervisor=msg,
                          unchanged_s=round(now - changed, 3) if msg else None)
            atomic_json(args.state / "status.json", report)
            phase = (state, msg.get("state") if msg else None)
            if phase != previous:
                print(json.dumps(report, separators=(",", ":")), file=events, flush=True)
                previous = phase
            notify("READY=1\nWATCHDOG=1\nSTATUS=" + state)
            time.sleep(args.interval)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--host", required=True, help="previously authenticated SSH host")
    parser.add_argument("--status-file", required=True, help="remote supervisor status.json path")
    parser.add_argument("--state", type=Path, required=True)
    parser.add_argument("--interval", type=float, default=3)
    parser.add_argument("--timeout", type=int, default=5)
    parser.add_argument("--stale", type=float, default=15)
    args = parser.parse_args()
    if not args.host or args.host.startswith("-") or not 0 < args.interval < args.stale or args.timeout < 1:
        parser.error("invalid SSH host or observation intervals")
    run(args)
