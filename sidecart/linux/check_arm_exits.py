"""Check the linked Pico history encoder using Pterm records measured in Hatari."""
import argparse
import json
from pathlib import Path
import secrets
import struct

from unicorn.arm_const import (UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0,
                               UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_SP)

from ..tos_records import decode
from .check_arm_delivery import Cartridge, requests


def history_page(cart, after):
    cpu, fw = cart.fw.cpu, cart.fw
    line = f'{{"diag":2,"after":{after}}}\n'.encode("ascii")
    guard = secrets.token_bytes(16)
    cpu.mem_write(cart.request, line)
    cpu.mem_write(cart.out + 640, guard)
    stop = 0x101ffff0
    sp = cpu.reg_read(UC_ARM_REG_SP)
    cpu.reg_write(UC_ARM_REG_SP, sp - 8)
    cpu.mem_write(sp - 8, struct.pack("<I", cart.out))
    cpu.reg_write(UC_ARM_REG_LR, stop | 1)
    cpu.reg_write(UC_ARM_REG_R0, cart.request)
    cpu.reg_write(UC_ARM_REG_R1, len(line))
    cpu.reg_write(UC_ARM_REG_R2, 0)
    cpu.reg_write(UC_ARM_REG_R3, 1)
    cpu.emu_start(fw.symbols["diag_line"] | 1, stop, count=300000)
    if cpu.reg_read(UC_ARM_REG_PC) != stop or cpu.reg_read(UC_ARM_REG_SP) != sp - 8:
        raise RuntimeError("diagnostic handler failed to return")
    cpu.reg_write(UC_ARM_REG_SP, sp)
    n = cpu.reg_read(UC_ARM_REG_R0)
    if not 0 < n < 640 or cpu.mem_read(cart.out + 640, 16) != guard:
        raise ValueError("diagnostic reply crossed the output boundary")
    data = bytes(cpu.mem_read(cart.out, n + 1))
    if data[-2:] != b"\n\0":
        raise ValueError("incomplete diagnostic record")
    return json.loads(data[:-1])


def check(elf, log, history):
    cart = Cartridge(elf)
    fw, cpu = cart.fw, cart.fw.cpu

    def divide64():
        # The RP2040 divider registers used by the SDK are not in Unicorn.
        # The ARM runtime returns quotient in r0:r1 and remainder in r2:r3.
        left = cpu.reg_read(UC_ARM_REG_R0) | (cpu.reg_read(UC_ARM_REG_R1) << 32)
        right = cpu.reg_read(UC_ARM_REG_R2) | (cpu.reg_read(UC_ARM_REG_R3) << 32)
        quotient, remainder = divmod(left, right)
        cpu.reg_write(UC_ARM_REG_R1, quotient >> 32)
        cpu.reg_write(UC_ARM_REG_R2, remainder & 0xffffffff)
        cpu.reg_write(UC_ARM_REG_R3, remainder >> 32)
        return quotient

    fw.replace_service("__wrap___aeabi_uldivmod", divide64)
    captures = [decode(row) for line in history.read_text().splitlines()
                if "tos" in (row := json.loads(line))]
    if [c[0]["exception"] for c in captures] != [2, 4]:
        raise ValueError("use the USB history produced by check_tos_exits")
    pair = requests(log)
    for operation in ("K", "dclick"):
        cart.invoke(pair[operation], 0, "new")

    def append(meta, data, size=124):
        owner = int(meta["observed_owner"], 16)
        cpu.reg_write(UC_ARM_REG_R1, meta["pico_ms"])
        fw.call("diag_drive_call", 0x44c)
        fw.call("diag_pterm_owner", owner)
        # Pterm registers are sent least significant word first. The 68000
        # sends the memory buffer as big-endian words in address order.
        words = struct.pack("<III54H", owner, 0x544f5331, 108, *struct.unpack(">54H", data))
        cpu.mem_write(cart.request, words)
        cpu.reg_write(UC_ARM_REG_R1, size)
        fw.call("diag_pterm_tos", cart.request)

    append(*captures[1], size=122)
    if "tos" in history_page(cart, 0):
        raise ValueError("accepted short record")
    for i in range(10):
        append(*captures[i % 2])
        append(*captures[i % 2])
    for _ in range(135):
        cpu.reg_write(UC_ARM_REG_R1, 0xffffffff)
        fw.call("diag_drive_call", 0x43d)
    fw.call("vs_control_guest_reset", 0)
    for operation in ("K", "dclick"):
        cart.invoke(pair[operation], 20, "retired")
    cursor = 0
    for number in range(3, 11):
        page = history_page(cart, cursor)
        detail, raw = decode(page)
        meta, expected = captures[(number - 1) % 2]
        if (detail["number"] != number or raw != expected or page["after"] != cursor or
                detail["observed_owner"] != meta["observed_owner"] or detail["pico_ms"] != meta["pico_ms"]):
            raise ValueError("unexpected retained record or owner")
        cursor = page["through"]
    last = history_page(cart, cursor)
    if "tos" in last or len(last["calls"]) != 12 or last["lost"] != 8:
        raise ValueError("Pterm history did not resume the drive log")
    print("PASS linked ARM record ordering, duplicate suppression, short record, two ring wraps,",
          "reply bounds and guest reset with two pending inputs")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("elf", "log", "history"):
        parser.add_argument(name, type=Path)
    check(**vars(parser.parse_args()))
