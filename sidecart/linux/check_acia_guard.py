"""Execute the linked pre-auto check on a 68000 across all eleven boot predicates."""
import argparse
from itertools import product
from pathlib import Path
import struct

from unicorn import Uc, UC_ARCH_M68K, UC_HOOK_MEM_READ, UC_HOOK_MEM_WRITE, UC_MODE_BIG_ENDIAN
from unicorn.m68k_const import (UC_CPU_M68K_M68000, UC_M68K_REG_A0, UC_M68K_REG_A7,
                                UC_M68K_REG_D0, UC_M68K_REG_PC, UC_M68K_REG_SR)


def check(image):
    rom = image.read_bytes()
    magic, _, entry = struct.unpack_from(">3I", rom)
    if magic != 0xabcdef42 or entry >> 24 != 8:
        raise ValueError("expected the original pre-auto cartridge header")
    base = 0xfa0000
    start = entry & 0xffffff
    # Stop before the pre-existing PEA start_msg and Cconws call.
    begin = start - base
    stop = rom.index(b"\x46\xdf\x48\x79", begin, begin+180) + 2
    if rom[stop+6:stop+12] != bytes.fromhex("3f3c 0009 4e41"):
        raise ValueError("guard must return to the normal setup message")
    cpu = Uc(UC_ARCH_M68K, UC_MODE_BIG_ENDIAN)
    cpu.ctl_set_cpu_model(UC_CPU_M68K_M68000)
    for address, span in ((0, 0x10000), (base, 0x30000), (0xfffff000, 0x1000)):
        cpu.mem_map(address, span)
    cpu.mem_write(base, rom)
    port = 0xfffffa00
    accesses = []
    writes = []

    def write(uc, kind, address, length, value, context):
        writes.append((address, length, value, uc.reg_read(UC_M68K_REG_SR) & 0x700))

    def read(uc, kind, address, length, value, context):
        if address >= 0xfffff000:
            accesses.append((address, length))

    cpu.hook_add(UC_HOOK_MEM_WRITE, write)
    cpu.hook_add(UC_HOOK_MEM_READ, read)
    stack = 0xff00
    regs = {reg: 0xa4760000 + reg for reg in
            [*(UC_M68K_REG_D0+i for i in range(8)), *(UC_M68K_REG_A0+i for i in range(7))]}
    regs[UC_M68K_REG_A7] = stack
    allowed = {(port+offset, 1) for offset in (1, 3, 5, 9, 13, 17, 21, 23)}
    total = raised = 0
    for flags in product((False, True), repeat=11):
        known, old, original, routing, input_pin, falling, enabled, unmasked, low, idle, clear = flags
        cpu.mem_write(0x4f2, struct.pack(">I", 0xfc0000 if known else 0xe00000))
        cpu.mem_write(0xfc0002, struct.pack(">H", 0x0100 if old else 0x0102))
        cpu.mem_write(0x118, struct.pack(">I", 0xfc281c if original else 0x13000))
        # Preserve unrelated bits even when other MFP inputs are active.
        aer = 0x89 if falling else 0x99
        mfp = {0x17: 0x48 if routing else 0x40, 5: 0x20 if input_pin else 0x30,
               3: aer, 9: 0x64 if enabled else 0x24, 0x15: 0x64 if unmasked else 0x24,
               1: 0x62 if low else 0x72, 17: 0x20 if idle else 0x60, 13: 4 if clear else 0x44}
        for offset, value in mfp.items():
            cpu.mem_write(port+offset, bytes([value]))
        for status in (0x2000, 0x231f, 0x2704):
            cpu.reg_write(UC_M68K_REG_SR, status)
            for reg, value in regs.items():
                cpu.reg_write(reg, value)
            accesses.clear()
            writes.clear()
            cpu.emu_start(start, base+stop, count=64)
            expected = [(stack-2, 2, status, status & 0x700)]
            if all(flags):
                expected.extend([(port+3, 1, aer | 16, 0x700), (port+3, 1, aer, 0x700)])
                raised += 1
            after = {**regs, UC_M68K_REG_PC: base+stop, UC_M68K_REG_SR: status}
            if (any(cpu.reg_read(r) != v for r, v in after.items()) or
                    set(accesses)-allowed or writes != expected or cpu.mem_read(port+3, 1)[0] != aer):
                raise ValueError(f"bad 68000 guard {flags} SR={status:#x} {accesses=} {writes=}")
            total += 1
    print(f"PASS linked pre-auto, {total} cases, {raised} guarded edge pairs, "
          "unchanged registers, AER and status, no ACIA data access")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path, help="symbols/BOOT.BIN from the ACIA comparison build")
    check(parser.parse_args().image)
