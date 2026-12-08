"""Exercise the isolated bench firmware on one USB port and print the observations."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import select
import termios
import time
import tty


def wait(check, timeout, message):
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        value = check()
        if value:
            return value
        time.sleep(.05)
    raise TimeoutError(message)


def read_attr(path):
    try:
        return path.read_text().strip()
    except FileNotFoundError:
        return ""


def endpoint(port, serial):
    if (read_attr(port / "product") != "Sidecart Watchdog" or
            read_attr(port / "serial").upper() != serial.upper()):
        return None
    for dev in Path("/sys/class/tty").glob("ttyACM*"):
        if port.resolve() in dev.resolve().parents and (Path("/dev") / dev.name).exists():
            return Path("/dev") / dev.name
    return None


@contextmanager
def opened(device):
    fd = os.open(device, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
    try:
        tty.setraw(fd)
        termios.tcflush(fd, termios.TCIFLUSH)
        yield fd
    finally:
        os.close(fd)


def ask(fd, command):
    wire = (command + "\n").encode("ascii")
    if os.write(fd, wire) != len(wire):
        raise OSError("short command write")
    end = time.monotonic() + 3
    data = bytearray()
    while time.monotonic() < end and len(data) < 512:
        if select.select([fd], [], [], max(0, end - time.monotonic()))[0]:
            block = os.read(fd, 512)
            if not block:
                raise ConnectionError("USB disconnected before the reply")
            data.extend(block)
            if b"\n" in data:
                record = json.loads(data.split(b"\n")[0])
                print(json.dumps(dict(time=time.monotonic(), command=command, reply=record)), flush=True)
                return record
    raise TimeoutError(command)


def check(port, serial, previous_token=None):
    def device():
        return wait(lambda: endpoint(port, serial), 15, "bench CDC did not enumerate on the selected port")
    if previous_token is not None:
        with opened(device()) as fd:
            old = ask(fd, "STATUS")
            retained = old["previous"] == "held" and old["saved_a"] == previous_token
            if retained:
                if old["timer_enabled"] or old["armed"]:
                    raise RuntimeError("old trial has a live timer")
                address = read_attr(port / "devnum")
                wire = f"CLEAR {previous_token}\n".encode()
                if os.write(fd, wire) != len(wire):
                    raise OSError("short clear request")
                print("Clearing the archived previous trial for a planned restart", flush=True)
        if retained:
            wait(lambda: read_attr(port / "devnum") != address, 8, "planned restart did not occur")
    with opened(device()) as fd:
        old_address = read_attr(port / "devnum")
        first = ask(fd, "STATUS")
        hw = ask(fd, "HARDWARE")
        if not (first["armed"] and first["timer_enabled"] and first["fault_hook"] and first["previous"] == "none" and hw["enabled"]):
            raise RuntimeError("fresh runtime did not arm or install its core-0 handler")
        token = secrets.randbelow(65535) + 1
        start = time.monotonic()
        before = ask(fd, f"STALL {token}")
        if before["last_command"] != token or not before["armed"]:
            raise RuntimeError("firmware did not acknowledge the test token")
        limit = before["limit_ms"] / 1000
    wait(lambda: read_attr(port / "devnum") != old_address, limit + 8,
         "device did not leave its original USB address")
    elapsed = time.monotonic() - start
    if elapsed < limit - .5:
        raise RuntimeError(f"device disconnected early after {elapsed:.3f}s")
    with opened(device()) as fd:
        new_address = read_attr(port / "devnum")
        after = ask(fd, "STATUS")
        hw = ask(fd, "HARDWARE")
        if not (new_address and new_address != old_address and hw["sdk_watchdog_reset"]
                and hw["reason"] & 1 and not hw["enabled"] and not after["timer_enabled"] and not after["armed"]
                and after["previous"] == "watchdog" and after["saved_a"] == token
                and after["saved_b"] == before["last_feed_ms"]):
            raise RuntimeError("timer cause, retained scratch or recovery hold mismatch")
        time.sleep(limit + .3)
        last = ask(fd, "HARDWARE")
        final = ask(fd, "STATUS")
        if (hw["uptime_ms"] < 8500 or last["enabled"] or last["uptime_ms"] - hw["uptime_ms"] < before["limit_ms"]
                or final != after or read_attr(port / "devnum") != new_address):
            raise RuntimeError("recovery hold did not persist on the same boot")
    print(f"PASS elapsed to USB departure {elapsed:.3f}s, hardware timer reset, matching token/feed, one reboot and sustained hold", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("port", type=Path, help="USB device under /sys/bus/usb/devices")
    parser.add_argument("serial", help="Pico flash unique ID as hex without 0x")
    parser.add_argument("--previous-token", type=int, help="retire this previously archived held bench trial")
    opts = parser.parse_args()
    check(opts.port, opts.serial, opts.previous_token)
