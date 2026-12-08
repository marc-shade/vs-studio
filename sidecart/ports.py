"""Command transports for the SidecarTridge clients."""
from contextlib import ExitStack, contextmanager
import fcntl
import json
import os
from pathlib import Path
import select
import ssl
import stat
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
    port.add_argument("--wifi", type=address, metavar="HOST[:PORT]",
                      help="TLS 1.2 PSK connection (default port 41680, key in VS_STUDIO_WIFI_PSK)")


def command_port(opt):
    if opt.wifi is not None:
        return wifi_connection(opt.wifi)
    return client(opt.link) if opt.link else connection(opt.tty)


def studio_opens(message):
    studio = message.get("studio")
    polls = studio.get("polls") if isinstance(studio, dict) else None
    return polls.get("opens") if isinstance(polls, dict) else None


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
