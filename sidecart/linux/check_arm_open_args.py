"""Replay guest Fopen argument markers into the linked diagnostic encoder."""
import argparse
import struct
from pathlib import Path

from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3

from ..trap_records import OPEN_KINDS, decode, extract
from .check_arm_delivery import Cartridge
from .check_arm_exits import history_page


def run(elf, captures):
    records = [r for path in captures for r in extract(path)]
    if {r["event"] for r in records} != set(OPEN_KINDS.values()) or len(records) < 2:
        raise ValueError("need both observed argument outcomes")
    cart = Cartridge(elf)
    fw, cpu = cart.fw, cart.fw.cpu

    def divide64():
        # Only the SDK peripheral for 64-bit division is replaced here.
        read = cpu.reg_read
        quotient, remainder = divmod(read(UC_ARM_REG_R0) | read(UC_ARM_REG_R1) << 32,
                                     read(UC_ARM_REG_R2) | read(UC_ARM_REG_R3) << 32)
        cpu.reg_write(UC_ARM_REG_R1, quotient >> 32)
        cpu.reg_write(UC_ARM_REG_R2, remainder & 0xffffffff)
        cpu.reg_write(UC_ARM_REG_R3, remainder >> 32)
        return quotient & 0xffffffff

    fw.replace_service("__wrap___aeabi_uldivmod", divide64)
    tags = {"open_args_selected": 0x47415231, "open_args_refused": 0x47414531}

    def append(row, length):
        cpu.reg_write(UC_ARM_REG_R1, row["ms"])
        fw.call("diag_drive_call", 0x482)
        cpu.mem_write(cart.request, struct.pack("<4I", tags[row["event"]], int(row["pc"], 16),
                                               int(row["sr"]+row["op"], 16),
                                               int(row["argument_address"], 16)))
        cpu.reg_write(UC_ARM_REG_R1, length)
        cpu.reg_write(UC_ARM_REG_R2, 0)
        fw.call("diag_guard_frame", cart.request)

    short = [next(row for row in records if row["event"] == kind) for kind in tags]
    for row in short:
        append(row, 18)
    first = history_page(cart, 0)
    if "frames" in first or first["through"] != len(short):
        raise ValueError("short argument payload accepted or lost command")
    # Read each example before cycling the ring so no incident is skipped.
    keys = ("ms", "event", "pc", "sr", "op", "argument_address")
    after = len(short)
    for row in records:
        append(row, 20)
        actual, = decode(history_page(cart, after))
        after += 1
        if actual["seq"] != after or any(row[k] != actual[k] for k in keys):
            raise ValueError(f"ARM encoder differs from the guest at call {after}")
    for i in range(256):
        append(records[i % len(records)], 20)
    cursor = after
    latest = after+256
    total = 0
    while cursor < latest:
        page = history_page(cart, cursor)
        if page["lost"] != (128 if cursor == after else 0) or not cursor < page["through"] <= latest:
            raise ValueError("incomplete history")
        for actual in decode(page):
            expected = records[(128+total) % len(records)]
            if actual["seq"] != after+129+total or any(actual[k] != expected[k] for k in keys):
                raise ValueError("retained records disagree with guest after history wrap")
            total += 1
        cursor = page["through"]
    if total != 128:
        raise ValueError(f"expected 128 retained argument observations, got {total}")
    print(f"PASS {len(records)} guest examples, short inputs rejected, {total} retained after two wraps")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("captures", type=Path, nargs="+")
    run(**vars(parser.parse_args()))
