"""Round trip Hatari frame observations through the linked Pico diagnostic code."""
import argparse
from pathlib import Path
import struct

from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3

from ..trap_records import decode, extract, KINDS
from .check_arm_delivery import Cartridge
from .check_arm_exits import history_page


def run(elf, captures):
    records = [r for path in captures for r in extract(path)]
    if {row["event"] for row in records} != set(KINDS.values()):
        raise ValueError("supply all four frame types captured by Hatari")
    cart = Cartridge(elf)
    fw, cpu = cart.fw, cart.fw.cpu

    def divide64():
        # The SDK routes division to an RP2040 peripheral outside Unicorn.
        num = cpu.reg_read(UC_ARM_REG_R0) | (cpu.reg_read(UC_ARM_REG_R1) << 32)
        den = cpu.reg_read(UC_ARM_REG_R2) | (cpu.reg_read(UC_ARM_REG_R3) << 32)
        q, r = divmod(num, den)
        cpu.reg_write(UC_ARM_REG_R1, q >> 32)
        cpu.reg_write(UC_ARM_REG_R2, r & 0xffffffff)
        cpu.reg_write(UC_ARM_REG_R3, r >> 32)
        return q & 0xffffffff

    fw.replace_service("__wrap___aeabi_uldivmod", divide64)

    def append(record, length):
        is_exit = record["event"] == "termination"
        cpu.reg_write(UC_ARM_REG_R1, record["ms"])
        fw.call("diag_drive_call", 0x44c if is_exit else 0x482)
        if is_exit:
            tag = int(record["owner"], 16)
            fw.call("diag_pterm_owner", tag)
        else:
            tag = {"dispatch_recovered": 0x47525231, "dispatch_refused": 0x47455231,
                   "status_restored": 0x47535231}[record["event"]]
        address = record.get("argument_address", record.get("saved_sr_address"))
        data = struct.pack("<4I", tag, int(record["pc"], 16),
                           int(record["sr"]+record["op"], 16), int(address, 16))
        cpu.mem_write(cart.request, data)
        cpu.reg_write(UC_ARM_REG_R1, length)
        cpu.reg_write(UC_ARM_REG_R2, int(is_exit))
        fw.call("diag_guard_frame", cart.request)

    for record in records:
        append(record, 18)
    short = history_page(cart, 0)
    if "frames" in short or short["through"] != len(records):
        raise ValueError("short payload accepted or wrong history position")
    if len(records) > 12:
        raise ValueError("supply one set of at most 12 captured examples")
    total = len(records)
    copies = 260
    for i in range(copies):
        append(records[i % len(records)], 20)
    total += copies
    cursor = 0
    count = 0
    while cursor < total:
        page = history_page(cart, cursor)
        if page["lost"] != (total - 128 if cursor == 0 else 0) or page["through"] <= cursor:
            raise ValueError("wrong loss count or diagnostic stall")
        for row in decode(page):
            index = copies - 128 + count
            record = records[index % len(records)]
            if row["seq"] != total - 128 + count + 1:
                raise ValueError("retained frame out of order")
            for key in ("event", "ms", "pc", "sr", "op", "argument_address", "saved_sr_address", "owner"):
                if row.get(key) != record.get(key):
                    raise ValueError(f"linked encoder and Hatari disagree on {key}")
            count += 1
        cursor = page["through"]
    if count != 128 or cursor != total:
        raise ValueError("not all retained frames were returned")
    print(f"PASS {len(records)} Hatari examples, short payloads rejected, all {count} retained "
          "frames matched after two history wraps on the linked Cortex-M0")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("elf", type=Path)
    cli.add_argument("captures", nargs="+", type=Path)
    run(**vars(cli.parse_args()))
