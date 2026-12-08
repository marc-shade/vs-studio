"""Compare GEMDRIVE dispatches around a known child exit on a throwaway Hatari disk."""
import json
from itertools import groupby
from pathlib import Path
import shutil
import struct
import subprocess
import time


def image(source: Path, work: Path, mode: str):
    dest = work / "test-child-only.st"
    shutil.copyfile(source, dest)
    # Keep the six desktop filenames and exact mouse coordinates from the
    # captured A: window. Only this private disk contains the test child.
    body = bytes.fromhex("4267 4e41") if mode == "normal" else bytes.fromhex("4afc")
    child = work / "child.prg"
    child.write_bytes(struct.pack(">H6IH", 0x601a, len(body), 0, 0, 0, 0, 0, 1) + body)
    subprocess.run(["mcopy", "-o", "-i", dest, child, "::VSTUDIO.PRG"], check=True)
    if subprocess.check_output(["mtype", "-i", dest, "::VSTUDIO.PRG"]) != child.read_bytes():
        raise RuntimeError("test child read-back mismatch")
    return dest


def compare(mode, work, sample, send, log):
    send("move 275 53")
    before = sample({"diag": 1})
    cursor = before["drive_seq"]
    calls = []
    owners = []
    has_owners = False
    first_exit_ms = None
    send("dclick 392 53")

    def drain(head):
        nonlocal cursor, has_owners, first_exit_ms
        while cursor < head:
            page = sample({"diag": 2, "after": cursor})
            log("child_history", **page)
            if page["lost"] or page["through"] != cursor + len(page["calls"]) or not page["calls"]:
                raise RuntimeError("incomplete firmware history across the child exit")
            if "pterm_owners" in page:
                has_owners = True
                term_indices = [i for i, (_, command) in enumerate(page["calls"]) if command == 0x044c]
                if [i for i, base in page["pterm_owners"]] != term_indices:
                    raise RuntimeError("missing or misassigned process basepage")
                owners.extend(base for i, base in page["pterm_owners"])
            for ms, command in page["calls"]:
                if command == 0x044c and first_exit_ms is None:
                    first_exit_ms = ms
            calls.extend(page["calls"])
            cursor = page["through"]
    # GEM acknowledges the double-click before it has loaded the child.
    # Observe five full seconds starting from the recorded termination.
    deadline = time.monotonic() + 30
    while True:
        state = sample({"diag": 1})
        drain(state["drive_seq"])
        if first_exit_ms is not None:
            post_exit_ms = (state["ms"] - first_exit_ms) & 0xffffffff
            if 5000 <= post_exit_ms < 0x80000000:
                break
        if time.monotonic() >= deadline:
            raise TimeoutError(f"child exit observation expired, first Pterm timestamp: {first_exit_ms}")
        time.sleep(.05)
    _, ack = send("crash")
    record = ack["crash"]
    if record.get("exception") != (4 if mode == "illegal" else None):
        raise RuntimeError(f"unexpected TOS record after {mode} child: {record}")
    if record["present"] != (mode == "illegal"):
        raise RuntimeError("crash record validity mismatch")
    codes = [command for ms, command in calls]
    lengths = [sum(1 for _ in run) for command, run in groupby(codes) if command == 0x044c]
    result = dict(exit=mode, from_seq=before["drive_seq"] + 1, through_seq=cursor, calls=len(calls),
                  pico_ms=(state["ms"] - before["ms"]) & 0xffffffff, pterm_count=sum(lengths), longest_pterm_run=max(lengths, default=0),
                  post_exit_ms=post_exit_ms, gem_replied=True, tos_record=record)
    if has_owners:
        result["pterm_basepages"] = owners
        if not owners or any(addr & 1 or not 0 < addr < 0x100000 for addr in owners):
            raise RuntimeError(f"invalid process basepage for the 1 MiB test ST: {owners}")
        if mode == "illegal" and int(record["pc"], 16) - 0x100 not in owners:
            raise RuntimeError("TOS fault PC differs from the decoded child's first instruction")
    (work / "child-result.json").write_text(json.dumps(result, indent=2) + "\n")
    if not lengths:
        raise RuntimeError("no GEMDRIVE Pterm dispatch captured for the child")
    print(f"PASS {mode} child, {sum(lengths)} Pterm calls, longest run {max(lengths)}, uninterrupted drive history, responsive GEM")
