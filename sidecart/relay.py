#!/usr/bin/env python3
"""Share a VS Studio cartridge with local clients through two owner-only FIFOs."""
import argparse
from contextlib import ExitStack
import json
import os
from pathlib import Path
import re
import select
import signal
import ssl
import time
import termios
import sys

# Import the shared client in script and module entry points.
if __package__:
    from .bench_camera import BenchCamera
    from .debug_log import DebugLog, DriveHistory, default_path, describe
    from .ports import connection, studio_opens
    from .wifi import address, wifi_connection
else:
    from bench_camera import BenchCamera
    from debug_log import DebugLog, DriveHistory, default_path, describe
    from ports import connection, studio_opens
    from wifi import address, wifi_connection

LIMITS = {"S": (), "A": (), "T": (), "I": (), "G": (), "B": (249,), "J": (31,),
          "F": (15,), "K": (255,), "D": (639, 199, 639, 199),
          **{op: (639, 199) for op in ("C", "H", "M", "U")}}


def allowed(line):
    try:
        msg = json.loads(line)
    except (ValueError, UnicodeError, RecursionError):
        return False
    if isinstance(msg, dict) and "gem" in msg:
        token = msg["gem"]
        if not isinstance(token, str) or not re.fullmatch("[0-9a-f]{16}", token):
            return False
        if "cmd" in msg:
            data = msg["cmd"]
            if not isinstance(data, str) or not re.fullmatch(r"(?:[0-9a-f]{2}){1,224}", data):
                return False
            canonical = {"gem": token, "cmd": data}
        else:
            kind, part = msg.get("get"), msg.get("part")
            if kind not in ("screen","keys") or type(part) is not int or not 0 <= part <= (250 if kind=="screen" else 2):
                return False
            canonical = {"gem": token, "get": kind, "part": part}
        return line == json.dumps(canonical, separators=(",", ":")).encode("ascii")
    if not isinstance(msg, dict) or type(msg.get("v")) is not int or msg["v"] != 1:
        return False
    op, token = msg.get("op"), msg.get("id")
    if not isinstance(op, str) or op not in LIMITS or not isinstance(token, str) or not re.fullmatch("[0-9a-f]{16}", token):
        return False
    bounds = LIMITS[op]
    args = msg.get("args", [])
    if not isinstance(args, list) or len(args) != len(bounds):
        return False
    if any(type(v) is not int or not 0 <= v <= bound for v, bound in zip(args, bounds)):
        return False
    if op == "J" and not args[0]:
        return False
    canonical = {"v": 1, "id": token, "op": op}
    if bounds:
        canonical["args"] = args
    return line == json.dumps(canonical, separators=(",", ":")).encode("ascii")


# The Pico expires a TLS session after 120 seconds without application I/O.
WIFI_KEEPALIVE = 60


def serve(upstream, directory, log, pico_stats, camera):
    wifi = isinstance(upstream, ssl.SSLSocket)
    transport = "wifi" if wifi else "usb"
    if wifi:
        # The shared connect timeout also covers DNS and the handshake. Give
        # subsequent TLS I/O its own bounded timeout once the session is open.
        upstream.settimeout(5)
    directory.mkdir(mode=0o700)
    with ExitStack() as stack:
        stack.callback(directory.rmdir)
        channels = []
        for name in ("input", "output"):
            path = directory / name
            os.mkfifo(path, 0o600)
            stack.callback(path.unlink)
            fd = os.open(path, os.O_RDWR | os.O_NONBLOCK)
            stack.callback(os.close, fd)
            channels.append(fd)
        rx, tx = channels
        print("Studio endpoint", directory, flush=True)
        pending = bytearray()
        discard = False
        incoming = bytearray()
        oversize = False
        next_sample = time.monotonic() + (0 if pico_stats else WIFI_KEEPALIVE)

        waiting = {}
        poll_token = None
        poll_sequence = 0
        summaries_sent = summaries_received = 0
        history = DriveHistory()

        def send(line):
            nonlocal next_sample, summaries_sent
            # Record exactly what the transport accepted. A short write ends the
            # session because the peer may already hold a partial command.
            count = upstream.send(line) if wifi else os.write(upstream, line)
            detail = describe(line)
            log.event(transport + "_tx", hex=line[:count].hex(), **detail)
            if detail.get("channel") in ("gem", "studio"):
                channel, token = detail["channel"], detail["id"]
                if channel not in waiting or waiting[channel][0] != token:
                    waiting[channel] = (token, time.monotonic(), False)
            if count != len(line):
                medium = "Wi-Fi" if wifi else "serial"
                raise OSError(f"short {medium} write ({count}/{len(line)})")
            if line == b'{"diag":1}\n':
                summaries_sent += 1
            if wifi and not pico_stats:
                next_sample = time.monotonic() + WIFI_KEEPALIVE

        def forward(line):
            try:
                count = os.write(tx, line)
            except BlockingIOError:
                count = 0
            if count != len(line):
                log.event("client_output_dropped", hex=line[count:].hex())

        while True:
            timeout = max(0, next_sample - time.monotonic()) if pico_stats or wifi else None
            if waiting or (camera and camera.future):
                timeout = min(timeout, 1) if timeout is not None else 1
            buffered = wifi and upstream.pending()
            readable, _, _ = select.select([upstream, rx], [], [], 0 if buffered else timeout)
            if buffered or upstream in readable:
                data = upstream.recv(512) if wifi else os.read(upstream, 512)
                if not data:
                    raise ConnectionError("cartridge disconnected")
                log.event(transport + "_rx", hex=data.hex())
                for value in data:
                    if not oversize:
                        incoming.append(value)
                    if value == 10:
                        if not oversize:
                            detail = describe(incoming)
                            log.event("reply", **detail)
                            channel = detail.get("channel")
                            token = detail.get("id")
                            pending_reply = waiting.get(channel)
                            if pending_reply and pending_reply[0] == token:
                                waiting.pop(channel)
                                if camera and not pending_reply[2] and detail["message"].get("result") == "expired":
                                    camera.trigger("expired", token)
                            requested_summary = (channel == "pico" and detail["message"].get("diag") == 1
                                                 and summaries_received < summaries_sent)
                            if requested_summary:
                                summaries_received += 1
                            if channel == "pico" and (wifi or pico_stats or requested_summary):
                                message = detail["message"]
                                if requested_summary and poll_token and summaries_received >= poll_sequence:
                                    reply = {"studio_polls": poll_token, "opens": studio_opens(message)}
                                    forward(json.dumps(reply, separators=(",", ":")).encode("ascii") + b"\n")
                                    poll_token = None
                                if pico_stats and message.get("diag") == 1 and message.get("runtime_watchdog") is True:
                                    send(b'{"diag":3}\n')
                                after = history.request_after(detail["message"]) if pico_stats else None
                                if after is not None:
                                    send(f'{{"diag":2,"after":{after}}}\n'.encode("ascii"))
                            else:
                                forward(incoming)
                        incoming.clear()
                        oversize = False
                    elif len(incoming) > 640:
                        log.event("invalid_reply", reason="oversized")
                        incoming.clear()
                        oversize = True
            if rx in readable:
                data = os.read(rx, 512)
                log.event("client_rx", hex=data.hex())
                for value in data:
                    if value == 10:
                        poll = None if discard else re.fullmatch(rb'\{"studio_polls":"([0-9a-f]{16})"\}', pending)
                        if poll:
                            token = poll[1].decode("ascii")
                            send(b'{"diag":1}\n')
                            if token != poll_token:
                                # Earlier keepalive replies carry no ID and can still be in flight.
                                poll_token, poll_sequence = token, summaries_sent
                        elif not discard and allowed(pending):
                            line = pending + b"\n"
                            send(line)
                        else:
                            log.event("client_request_rejected", oversized=discard)
                        pending.clear()
                        discard = False
                    elif len(pending) < 511:
                        pending.append(value)
                    else:
                        discard = True
            if camera:
                camera.collect()
            for channel, (token, began, reported) in waiting.items():
                elapsed = time.monotonic() - began
                if elapsed >= 5 and not reported:
                    log.event("awaiting_reply", channel=channel, id=token, elapsed_ms=int(1000*elapsed))
                    waiting[channel] = (token, began, True)
                    if camera:
                        camera.trigger("awaiting_reply", token)
            if (pico_stats or wifi) and time.monotonic() >= next_sample:
                send(b'{"diag":1}\n')
                if pico_stats:
                    next_sample = time.monotonic() + 1


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    upstream = ap.add_mutually_exclusive_group(required=True)
    upstream.add_argument("--tty", type=Path)
    upstream.add_argument("--wifi", type=address, metavar="HOST[:PORT]",
                          help="TLS-PSK upstream (port 41680 by default, key in VS_STUDIO_WIFI_PSK)")
    ap.add_argument("--directory", required=True, type=Path, help="new folder under a user-owned parent")
    ap.add_argument("--debug-log", type=Path, default=os.environ.get("VS_STUDIO_DEBUG_LOG"),
                    help="private JSONL file (default: operator state directory/vs-studio/remote.jsonl)")
    ap.add_argument("--pico-stats", action="store_true", help="sample the diagnostic firmware once per second")
    ap.add_argument("--evidence", type=Path, help="associated bench evidence directory recorded at startup")
    ap.add_argument("--camera", type=Path, help="V4L2 device for a fault snapshot in --evidence")
    args=ap.parse_args()
    if args.camera and (not args.evidence or not args.evidence.is_dir()):
        ap.error("--camera requires an existing --evidence directory")
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    try:
        with ExitStack() as stack:
            if args.tty is not None:
                fd = stack.enter_context(connection(args.tty))
                source = {"tty": str(args.tty)}
            if os.geteuid() == 0:
                # Only opening the selected tty can require elevated access.
                uid, gid = int(os.environ["SUDO_UID"]), int(os.environ["SUDO_GID"])
                if not uid:
                    raise PermissionError("run as the Studio operator")
                os.setgroups([])
                os.setgid(gid)
                os.setuid(uid)
            if args.wifi is not None:
                fd = stack.enter_context(wifi_connection(args.wifi))
                # Camera and other subprocesses do not need the handshake key.
                os.environ.pop("VS_STUDIO_WIFI_PSK", None)
                source = {"wifi": args.wifi[0], "port": args.wifi[1]}
            path = args.debug_log or default_path()
            log = DebugLog(path)
            camera = BenchCamera(args.camera, args.evidence, log) if args.camera else None
            try:
                log.event("connected", **source, endpoint=str(args.directory),
                          pico_stats=args.pico_stats, evidence=str(args.evidence) if args.evidence else None)
                print("Debug log", path, flush=True)
                serve(fd, args.directory, log, args.pico_stats, camera)
            except BaseException as exc:
                if camera and isinstance(exc, OSError):
                    camera.trigger("disconnect_or_io_error", None)
                log.event("closed", reason=type(exc).__name__, detail=str(exc))
                raise
            finally:
                if camera:
                    camera.close()
                log.close()
    except (ValueError, KeyError, OSError, RuntimeError, termios.error) as exc:
        print(exc, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
