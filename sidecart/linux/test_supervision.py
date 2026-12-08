"""Exercise independent supervisors with a disposable Hatari process and PTY."""
import json
import multiprocessing
import os
import re
from pathlib import Path
import signal
import subprocess
import sys
import time

from ..debug_log import DebugLog
from ..relay import serve


def relay_process(master, work):
    log = DebugLog(work / "relay.jsonl")
    try:
        serve(master, work / "link", log, True, None)
    finally:
        log.close()


def wait_for(predicate, timeout, message):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(.1)
    raise TimeoutError(message)


def exercise(work, master, fifo, hatari, command, sample, log, *, watchdog_build, peer_host, expected_guest):
    ctx = multiprocessing.get_context("fork")
    relay = ctx.Process(target=relay_process, args=(master, work))
    relay.start()
    unit = f"vs-emu-watch-{os.getpid()}.service"
    state = work / "observer"
    active = False
    peer = None
    try:
        subprocess.run(["systemd-run", "--user", "--collect", "--unit=" + unit,
                        "-p", "Type=notify", "-p", "WatchdogSec=4s",
                        "-p", "Restart=on-failure", "-p", "RestartSec=300ms",
                        "-p", "TimeoutAbortSec=1s", "-p", "TimeoutStopSec=1s",
                        "-p", "LimitCORE=0", sys.executable,
                        str(Path(__file__).resolve().parents[1] / "supervise.py"),
                        "--log", str(work / "relay.jsonl"), "--state", str(state),
                        "--expect", expected_guest, "--interval", ".2", "--link-timeout", "3",
                        "--guest-timeout", "5"], check=True)
        active = True

        def status():
            try:
                return json.loads((state / "status.json").read_text())
            except FileNotFoundError:
                return {}

        def expect(value, timeout=12):
            record = wait_for(lambda: (s if (s := status()).get("state") == value else None),
                              timeout, f"observer missed {value}")
            log("watchdog_gate", observed=value, report=record)
            print("PASS observer", value, flush=True)
            return record

        expect("observing")
        if peer_host:
            peer_state = work / "peer"
            peer = subprocess.Popen([sys.executable, "-m", "sidecart.peer_watch", "--host", peer_host,
                                     "--status-file", str(state / "status.json"), "--state", str(peer_state),
                                     "--interval", ".2", "--timeout", "3", "--stale", "1"],
                                    cwd=Path(__file__).resolve().parents[2])
            def peer_status():
                path = peer_state / "status.json"
                return json.loads(path.read_text())["state"] if path.exists() else None
            wait_for(lambda: peer_status() == "observing", 10, "SSH observer missed initial progress")
        for process, diagnosis in ((relay.pid, "relay_silent"), (hatari.pid, "pico_or_link_silent")):
            os.kill(process, signal.SIGSTOP)
            try:
                expect(diagnosis)
                if watchdog_build and process == relay.pid:
                    # diag 3 inspects the Pico counters without generating
                    # the diag 1 heartbeat normally sent by the paused relay.
                    seen = wait_for(lambda: (s if (s := sample(master, {"diag": 3}))["host_silences"] else None),
                                    50, "Pico missed the absent Linux heartbeat")
                    log("pico_detected_host_silence", report=seen)
                    print("PASS firmware detected the missing Linux heartbeat", flush=True)
            finally:
                os.kill(process, signal.SIGCONT)
            expect("observing")
        old_pid = status()["pid"]
        os.kill(old_pid, signal.SIGSTOP)
        if peer:
            wait_for(lambda: peer_status() == "linux_observer_stalled", 5, "SSH observer missed the stopped supervisor")
        wait_for(lambda: status().get("pid", old_pid) != old_pid, 20, "systemd did not restart the observer")
        expect("observing")
        restarts = subprocess.check_output(["systemctl", "--user", "show", unit,
                                             "-p", "NRestarts", "--value"], text=True).strip()
        if int(restarts) < 1:
            raise RuntimeError("systemd did not record watchdog recovery")
        if peer:
            wait_for(lambda: peer_status() == "observing", 10, "SSH observer missed supervisor recovery")
            print("PASS independent SSH observer detected the stalled Linux supervisor and recovery", flush=True)
        log("watchdog_gate", systemd_restarts=int(restarts))
        print("PASS systemd restarted the stopped observer", flush=True)

        # Fixed arithmetic exception in a disposable guest: validate the
        # CPU trace before parking this guest, independent of GEM or Pico USB.
        (work / "divide.bin").write_bytes(bytes.fromhex("7001 7200 80c1 60fe"))
        (work / "divide.ini").write_text("loadbin divide.bin $38000\ncpureg pc=$38000\n")
        with (work / "cpu-exceptions.raw").open("rb") as trace:
            trace.seek(0, os.SEEK_END)
            command(fifo, "hatari-debug parse divide.ini")
            def captured_divide():
                return any(b"cpu exception 5 " in line and b"buspc 38004" in line for line in trace)
            wait_for(captured_divide, 5, "missing 68000 divide exception at $38004")
        (work / "park.bin").write_bytes(bytes.fromhex("60fe"))
        (work / "park.ini").write_text("loadbin park.bin $38010\ncpureg sr=$2700\ncpureg pc=$38010\n")
        command(fifo, "hatari-debug parse park.ini")
        expect(expected_guest + "_poll_stalled")
        if watchdog_build:
            seen = wait_for(lambda: (s if (s := status().get("firmware_watchdog") or {}).get("guest_silences") else None),
                            65, "Pico missed the absent guest heartbeat")
            log("pico_detected_guest_silence", report=seen)
            print("PASS firmware detected the missing Atari heartbeat", flush=True)
        print("PASS parked 68000 detected while Pico and Linux continued reporting", flush=True)
    finally:
        if peer:
            peer.terminate()
            peer.wait(timeout=6)
        if active:
            subprocess.run(["systemctl", "--user", "stop", unit], check=False)
            with (work / "observer-journal.txt").open("w") as journal:
                subprocess.run(["journalctl", "--user", "-u", unit, "-n", "40", "--no-pager"],
                               stdout=journal, check=False)
        relay.terminate()
        relay.join(3)
        if relay.is_alive():
            relay.kill()
            relay.join()

def exercise_firmware(work, master, fifo, sample, command, log):
    before = sample(master, {"diag": 3})
    if not (before["armed"] and before["timer_enabled"] and before["previous"] == "none"):
        raise RuntimeError(f"fresh firmware failed to arm: {before}")
    log("firmware_before_stall", report=before)
    artifact = work / "hatari.log"
    with artifact.open("rb") as trace:
        trace.seek(0, os.SEEK_END)
        (work / "stall-firmware").touch()
        wait_for(lambda: any(b"VS watchdog expired" in line for line in trace),
                 25, "emulated firmware timer did not expire")
        wait_for(lambda: any(b"VS watchdog hold watchdog " in line for line in trace),
                 10, "rebooted Pico did not enter recovery before the guest warm reset")
        log("firmware_recovered_before_guest_reset")
    # A Pico reset takes the cartridge back to setup. A guest-only warm
    # reset lets the ST enter Drives setup again with retained Pico scratch.
    time.sleep(1)
    command(fifo, "hatari-shortcut warmreset")
    log("guest_warm_reset_after_pico_expiry")

    def held():
        try:
            state = sample(master, {"diag": 3})
        except TimeoutError:
            return None
        if state.get("previous") == "watchdog" and not state["armed"] and not state["timer_enabled"]:
            return state
        return None

    recovered = wait_for(held, 70, "resumed Drives did not report retained watchdog evidence")
    log("firmware_recovered", report=recovered)
    stalled = re.search(rb"VS watchdog stall command=(\d+) feed=(\d+)", artifact.read_bytes())
    if not stalled or (recovered["saved_a"], recovered["saved_b"]) != tuple(map(int, stalled.groups())):
        raise RuntimeError("retained command/feed differ from firmware state at the stall")
    start = sample(master, {"diag": 1})["ms"]
    def survived():
        return ((sample(master, {"diag": 1})["ms"] - start) & 0xffffffff) > before["limit_ms"]
    wait_for(survived, 30, "no progress through a full second watchdog interval")
    final = held()
    if not final or artifact.read_bytes().count(b"VS watchdog expired") != 1:
        raise RuntimeError("firmware failed the repeat-reset check")
    log("firmware_hold_survived", report=final)
    print("PASS one firmware watchdog expiry, retained last command and feed, recovery hold across another interval")
