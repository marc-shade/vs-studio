"""Run the linked 68000 owner transfer against a pre-GO Hatari RAM capture.

The OS image, captured RAM and matching cartridge all stay unmodified on disk.
Each negative case changes only the Unicorn copy.
"""
import argparse
from pathlib import Path
import struct

from unicorn import Uc, UC_ARCH_M68K, UC_HOOK_MEM_WRITE, UC_MODE_BIG_ENDIAN
from unicorn.m68k_const import (UC_CPU_M68K_M68000, UC_M68K_REG_A0, UC_M68K_REG_A7,
                                UC_M68K_REG_D0, UC_M68K_REG_PC, UC_M68K_REG_SR)


def get(b, pos):
    return struct.unpack_from(">I", b, pos)[0]


def check(image, tos, ram):
    start_sig = bytes.fromhex("7000 0cb8 00fc 0000 04f2")
    if len(tos) != 0x30000 or len(ram) != 1048576 or image.count(start_sig) != 1:
        raise ValueError("need the matched TOS 1.00, RAM capture and cartridge")
    start = image.index(start_sig)
    child_slot = get(image, image.index(bytes.fromhex("2879"), start, start+240)+2)
    if not 0xfa8000 <= child_slot < 0xfb0000:
        raise ValueError("missing GEMDRIVE basepage slot")
    sp = get(ram, 0x432)+962  # checked against the captured return frame below
    exit_pc = get(ram, sp)
    if not 0xfa1000 <= exit_pc < 0xfa2a00:
        raise ValueError("need a dump at the ownership decision before the child runs")
    tpa = get(ram, 0x56f0)
    env = get(ram, tpa)
    child = get(ram, tpa+4)
    parent = get(ram, 0x602c)
    end = get(ram, 0x436)
    if (get(ram, child) != child or get(ram, child+44) != get(ram, env+4)
            or {get(ram, tpa+12), get(ram, env+12)} != {parent}):
        raise ValueError("source memory does not contain TOS's fresh allocation pair")
    cases = {"captured": {}, "old ROM": {0x4f2: 0xe00000}, "no pool": {0x432: 0},
             "bad upper bound": {0x432: 0x11000}, "missing child": {child_slot: 0},
             "child outside RAM": {child_slot: end}, "parent mismatch": {0x602c: child},
             "not the TPA": {tpa+4: child+2}, "TPA size": {tpa+8: 0},
             "not the environment": {env+4: 0}, "child link": {child: child+2},
             "wrong p_env": {child+44: 0}, "wrong end": {child+4: child},
             "child owner": {tpa+12: 0}, "env owner": {env+12: 0},
             "same record": {tpa: tpa}, "odd child": {tpa+4: child|1, child_slot: child|1},
             "missing parent": {0x602c: 0, env+12: 0, tpa+12: 0},
             "child equals parent": {0x602c: child, env+12: child, tpa+12: child},
             "truncated TPA": {child_slot: end-2, tpa+4: end-2},
             "null environment": {env+4: 0, child+44: 0}}
    for addr in (0xfc0000, 0xfc7d3c, 0xfc7d40, 0xfc8094, 0xfc8098, 0xfc809e, 0xfc80a6):
        cases[f"ROM {addr:06x}"] = {addr: get(tos, addr-0xfc0000) ^ 1}
    for pointer in (0x56f0, tpa):
        for value in (0, 1, 0x7fe, 0x8381, get(ram, 0x432)-14, 0x100000, 0xFFFFFFFF):
            cases[f"link {pointer:x} value {value:x}"] = {pointer: value}
    failures = []
    for label, mutations in cases.items():
        cpu = Uc(UC_ARCH_M68K, UC_MODE_BIG_ENDIAN)
        cpu.ctl_set_cpu_model(UC_CPU_M68K_M68000)
        cpu.mem_map(0, len(ram))
        cpu.mem_map(0xfa0000, 0x50000)
        cpu.mem_write(0, ram)
        cpu.mem_write(0xfa0000, image)
        cpu.mem_write(0xfc0000, tos)
        cpu.mem_write(child_slot, struct.pack(">I", child))
        for addr, value in mutations.items():
            cpu.mem_write(addr, struct.pack(">I", value))
        cpu.reg_write(UC_M68K_REG_SR, 0x2300)
        cpu.reg_write(UC_M68K_REG_A7, sp)
        cpu.reg_write(UC_M68K_REG_A0, parent+228)
        writes = []

        def record(uc, access, addr, size, value, context):
            if (addr, size) != (sp-4, 4):
                writes.append((addr, size, value))

        cpu.hook_add(UC_HOOK_MEM_WRITE, record)
        cpu.emu_start(0xfa0000+start, exit_pc, count=140)
        expected = [(env+12, 4, child), (tpa+12, 4, child)] if not mutations else []
        if (cpu.reg_read(UC_M68K_REG_PC) != exit_pc or cpu.reg_read(UC_M68K_REG_A7) != sp+4
                or cpu.reg_read(UC_M68K_REG_A0) != parent+228
                or cpu.reg_read(UC_M68K_REG_D0) != int(not mutations) or writes != expected):
            failures.append((label, writes))
    if failures:
        raise ValueError(f"unexpected owner transfers: {failures}")
    print(f"PASS {len(cases)} linked 68000 ownership cases, both descriptors or neither")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("guest", "tos", "ram"):
        parser.add_argument(name, type=Path)
    opts = parser.parse_args()
    check(opts.guest.read_bytes(), opts.tos.read_bytes(), opts.ram.read_bytes())
