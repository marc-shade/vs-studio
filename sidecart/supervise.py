"""Observe a SidecarTridge relay log independently of the relay and device."""
import argparse
from collections import deque
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import socket
import time


def utc():
    return datetime.now(timezone.utc).isoformat(timespec="milliseconds")


def notify(message):
    path = os.environ.get("NOTIFY_SOCKET")
    if path:
        with socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM) as sock:
            sock.sendto(message.encode(), "\0" + path[1:] if path.startswith("@") else path)


def atomic_json(path, data):
    staging = path.with_suffix(".tmp")
    with staging.open("w") as stream:
        json.dump(data, stream, separators=(",", ":"))
        stream.write("\n")
    staging.replace(path)


class Health:
    def __init__(self):
        self.tx = self.rx = self.clock_advanced = None
        self.ms = None
        self.record = None
        self.watchdog = self.watchdog_at = None
        self.session = None
        self.recent = deque(maxlen=32)

    def update(self, event):
        kind = event.get("event")
        msg = event.get("message", {})
        if not isinstance(msg, dict) or msg.get("diag") not in (1, 3):
            return
        when = event.get("mono_ns")
        if type(when) != int:
            return
        when /= 1e9
        if self.session != event.get("session"):
            self.__init__()
            self.session = event.get("session")
        if msg["diag"] == 3:
            if kind == "reply" and msg.get("source") == "pico":
                self.watchdog = msg
                self.watchdog_at = when
            return
        if kind in ("usb_tx", "wifi_tx"):
            self.tx = when
        if kind != "reply" or msg.get("source") != "pico" or type(msg.get("ms")) != int:
            return
        if self.ms != msg["ms"]:
            self.clock_advanced = when
        self.ms = msg["ms"]
        self.rx = when
        self.record = msg
        self.recent.append(dict(utc=event.get("utc"), seq=event.get("seq"), report=msg))

    def report(self, now, expect, link_limit, guest_limit):
        def age(stamp):
            return round(now - stamp, 3) if stamp is not None and stamp <= now else None
        tx, rx, clock = age(self.tx), age(self.rx), age(self.clock_advanced)
        guests = {}
        if self.record:
            for name in ("gem", "studio"):
                polls = self.record.get(name, {}).get("polls") or {}
                ms = polls.get("last_ms")
                if polls.get("opens") and isinstance(ms, int):
                    guests[name] = ((self.ms - ms) & 0xffffffff) / 1000
                else:
                    guests[name] = None
        if tx is None:
            state = "waiting_for_relay"
        elif tx > link_limit:
            state = "relay_silent"
        elif rx is None or rx > link_limit:
            state = "pico_or_link_silent"
        elif clock is None or clock > link_limit:
            state = "pico_clock_stalled"
        elif expect != "auto" and (guests.get(expect) is None or guests[expect] > guest_limit):
            state = expect + "_poll_stalled"
        else:
            state = "observing"
        return dict(state=state, expected=expect, relay_session=self.session, tx_age_s=tx,
                    rx_age_s=rx, pico_progress_age_s=clock, guest_poll_age_s=guests,
                    firmware_watchdog=self.watchdog, watchdog_report_age_s=age(self.watchdog_at))


def watch(args):
    args.state.mkdir(mode=0o700, parents=True, exist_ok=True)
    if args.state.stat().st_uid != os.geteuid() or args.state.stat().st_mode & 0o077:
        raise PermissionError("use a private status directory owned by the watcher")
    import fcntl
    with (args.state / "watch.lock").open("a") as lock, (args.state / "events.jsonl").open("a") as events:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        health = Health()
        previous = None
        offset = 0
        identity = None
        skipping = False
        while True:
            try:
                with args.log.open("rb") as source:
                    info = os.fstat(source.fileno())
                    key = (info.st_dev, info.st_ino)
                    if key != identity or offset > info.st_size:
                        offset = max(0, info.st_size - 131072) if identity is None else 0
                        skipping = bool(offset)
                        identity = key
                    source.seek(offset)
                    # Bound work each turn so systemd also observes an overloaded watcher.
                    for _ in range(8192):
                        record = source.readline(65536)
                        if not record:
                            break
                        if not record.endswith(b"\n"):
                            if len(record) == 65536 or skipping:
                                offset = source.tell()
                                skipping = True
                            else:
                                break
                            continue
                        offset = source.tell()
                        if skipping:
                            skipping = False
                            continue
                        try:
                            event = json.loads(record)
                        except (ValueError, UnicodeError, RecursionError):
                            continue
                        if isinstance(event, dict):
                            health.update(event)
            except FileNotFoundError:
                identity = None
                health = Health()
            now = time.monotonic()
            report = health.report(now, args.expect, args.link_timeout, args.guest_timeout)
            report.update(utc=utc(), mono_ns=time.monotonic_ns(), pid=os.getpid())
            atomic_json(args.state / "status.json", report)
            if report["state"] != previous:
                incident = dict(report, previous=previous, samples=list(health.recent))
                print(json.dumps(incident, separators=(",", ":")), file=events, flush=True)
                previous = report["state"]
            notify("READY=1\nWATCHDOG=1\nSTATUS=" + report["state"])
            time.sleep(args.interval)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--log", required=True, type=Path, help="relay --debug-log with --pico-stats")
    parser.add_argument("--state", required=True, type=Path)
    parser.add_argument("--expect", choices=("auto", "gem", "studio"), default="auto")
    parser.add_argument("--link-timeout", type=float, default=6)
    parser.add_argument("--guest-timeout", type=float, default=45)
    parser.add_argument("--interval", type=float, default=1)
    args = parser.parse_args()
    if not 0 < args.interval < args.link_timeout or args.guest_timeout <= 0:
        parser.error("use a positive interval below the link timeout and a positive guest timeout")
    watch(args)


if __name__ == "__main__":
    main()
