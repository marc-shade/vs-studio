"""Command transports for the SidecarTridge clients."""
from contextlib import ExitStack, contextmanager
import errno
import fcntl
import json
import os
from pathlib import Path
import secrets
import select
import ssl
import stat
import sys
import termios
import time
import tty

if __package__:
    from .wifi import address, wifi_connection
else:
    from wifi import address, wifi_connection


@contextmanager
def connection(device):
    fd = os.open(device, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if not os.isatty(fd):
            raise ValueError("expected a USB serial tty")
        saved = termios.tcgetattr(fd)
        try:
            tty.setraw(fd)
            yield fd
        finally:
            termios.tcsetattr(fd, termios.TCSANOW, saved)
    finally:
        os.close(fd)


@contextmanager
def client(directory):
    with ExitStack() as stack:
        d = os.open(directory, os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY)
        stack.callback(os.close, d)
        meta = os.fstat(d)
        if meta.st_uid != os.geteuid() or meta.st_mode & 0o077:
            raise PermissionError("Studio endpoint must be a private directory owned by this user")
        fcntl.flock(d, fcntl.LOCK_EX | fcntl.LOCK_NB)
        channels = []
        for name, mode in (("input", os.O_WRONLY), ("output", os.O_RDONLY)):
            fd = os.open(name, mode | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=d)
            stack.callback(os.close, fd)
            info = os.fstat(fd)
            if not stat.S_ISFIFO(info.st_mode) or info.st_uid != meta.st_uid or info.st_mode & 0o077:
                raise PermissionError("invalid Studio endpoint FIFO")
            channels.append(fd)
        yield tuple(channels)


def port_arguments(parser):
    port = parser.add_mutually_exclusive_group(required=True)
    port.add_argument("--tty", type=Path)
    port.add_argument("--link", type=Path, help="owner-only directory created by relay.py")
    port.add_argument("--links", type=Path, nargs=2, metavar=("PREFERRED", "ALTERNATE"),
                      help="two relay directories for one cartridge, choose before sending any input")
    port.add_argument("--wifi", type=address, metavar="HOST[:PORT]",
                      help="TLS 1.2 PSK connection (default port 41680, key in VS_STUDIO_WIFI_PSK)")


def command_port(opt):
    if opt.wifi is not None:
        return wifi_connection(opt.wifi)
    if opt.links:
        return paired_client(*opt.links)
    return client(opt.link) if opt.link else connection(opt.tty)


@contextmanager
def paired_client(preferred, alternate):
    """Reserve both live relays and select once using a read-only Pico counter."""
    if preferred == alternate:
        raise ValueError("--links requires two different relay directories")
    # The Wi-Fi relay retires its FIFOs after a five-second silent probe
    # and starts the first fresh TLS connection after a one-second delay.
    # Give that attempt time to finish only if a relay was actually attached.
    deadline = time.monotonic() + 10
    attached = False
    with ExitStack() as stack:
        endpoints = {}
        unavailable = {}
        while True:
            for path in sorted((preferred, alternate)):
                if path in endpoints:
                    continue
                lease = ExitStack()
                try:
                    pipes = lease.enter_context(client(path))
                except BlockingIOError as exc:
                    raise RuntimeError(f"relay is in use: {path}") from exc
                except OSError as exc:
                    if exc.errno not in (errno.ENOENT, errno.ENXIO):
                        raise
                    unavailable[path] = exc.strerror
                else:
                    stack.callback(lease.close)
                    endpoints[path] = pipes, lease
                    attached = True
            for path in (preferred, alternate):
                remaining = deadline - time.monotonic()
                if path not in endpoints or remaining <= 0:
                    continue
                pipes, lease = endpoints[path]
                try:
                    studio_poll_count(pipes, min(1.5, remaining))
                except TimeoutError as exc:
                    # Keep the lock while a silent relay is still present.
                    unavailable[path] = str(exc)
                    continue
                except ConnectionError as exc:
                    # Never reuse a dead pair of FIFO descriptors. Re-open
                    # with the ordinary ownership checks and a fresh lock.
                    unavailable[path] = str(exc)
                    lease.close()
                    del endpoints[path]
                    continue
                if path != preferred:
                    print(f"Preferred relay {preferred} unavailable ({unavailable[preferred]})", file=sys.stderr)
                print(f"Selected relay {path}", file=sys.stderr)
                # Only probes may cross a reconnection. Even a lost reply
                # could mean the requested action has already run.
                yield pipes
                return
            remaining = deadline - time.monotonic()
            if not attached or remaining <= 0:
                reasons = ", ".join(f"{p} ({unavailable.get(p, 'probe deadline')})"
                                    for p in (preferred, alternate))
                raise ConnectionError(f"no responding cartridge relay: {reasons}")
            time.sleep(min(.1, remaining))


def studio_opens(message):
    studio = message.get("studio")
    polls = studio.get("polls") if isinstance(studio, dict) else None
    return polls.get("opens") if isinstance(polls, dict) else None


def studio_poll_count(fd, timeout):
    # The operator relay exposes just this counter to its FIFO clients.
    relay = isinstance(fd, tuple)
    token = secrets.token_hex(8) if relay else None
    request = (f'{{"studio_polls":"{token}"}}\n' if relay else '{"diag":1}\n').encode("ascii")
    for reply in replies(fd, request, timeout, .35 if relay else timeout, 640):
        if relay:
            if reply.get("studio_polls") != token:
                continue
            opens = reply.get("opens")
        else:
            if reply.get("diag") != 1:
                continue
            opens = studio_opens(reply)
        if type(opens) is not int or not 0 <= opens <= 0xffffffff:
            raise ValueError("cartridge did not report a Studio mailbox poll count")
        return opens
    raise TimeoutError("no Studio poll count from the cartridge or relay")


def replies(fd, request, timeout, interval, limit):
    """Poll one transaction with identical bytes until its absolute deadline."""
    writer, reader = fd if isinstance(fd, tuple) else (fd, fd)
    tls = isinstance(fd, ssl.SSLSocket)
    deadline = time.monotonic() + timeout
    retry_at = 0
    buf = bytearray()
    while (now := time.monotonic()) < deadline:
        if now >= retry_at:
            if tls:
                fd.settimeout(deadline - now)
                try:
                    fd.sendall(request)
                except TimeoutError as exc:
                    raise ConnectionError("Wi-Fi write timed out") from exc
            elif os.write(writer, request) != len(request):
                raise OSError("short serial write")
            retry_at = now + interval
        wait = min(retry_at, deadline) - time.monotonic()
        if wait <= 0:
            continue
        if tls:
            # recv also drains plaintext already buffered inside OpenSSL.
            fd.settimeout(wait)
            try:
                block = fd.recv(limit)
            except TimeoutError:
                continue
        else:
            if not select.select([reader], [], [], wait)[0]:
                continue
            block = os.read(reader, limit)
        if not block:
            raise ConnectionError("cartridge disconnected")
        buf.extend(block)
        while (end := buf.find(b"\n")) != -1:
            if end + 1 > limit:
                raise ValueError("cartridge reply exceeds limit")
            line = buf[:end]
            del buf[:end+1]
            try:
                reply = json.loads(line)
            except (ValueError, UnicodeError):
                continue
            if isinstance(reply, dict):
                yield reply
        if len(buf) >= limit:
            raise ValueError("cartridge reply exceeds limit")
