"""Exclusive connections to the cartridge tty and its owner-only local endpoint."""
from contextlib import ExitStack, contextmanager
import fcntl
import os
import stat
import termios
import tty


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
