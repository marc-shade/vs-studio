"""Execute the diagnostic UF2's linked Thumb fault handler on a Cortex-M0 model."""
import argparse
from pathlib import Path
import struct

from elftools.elf.elffile import ELFFile
from unicorn import Uc, UC_ARCH_ARM, UC_MODE_MCLASS, UC_MODE_THUMB
from unicorn.arm_const import (
    UC_ARM_REG_LR, UC_ARM_REG_MSP, UC_ARM_REG_PC, UC_ARM_REG_PSP, UC_CPU_ARM_CORTEX_M0,
)


def check(symbols_dir):
    raw = (symbols_dir / "rp.bin").read_bytes()
    with (symbols_dir / "rp.elf").open("rb") as stream:
        names = ELFFile(stream).get_section_by_name(".symtab")
        entry, chain, flash = [names.get_symbol_by_name(key)[0]["st_value"]
                               for key in ("capture_fault", "original_fault", "__flash_binary_start")]
    ram, ram_size = 0x20000000, 0x42000
    scratch = 0x4005800c
    stop = ram + 0x1000
    for label, stack, use_psp, valid in (
        ("main stack", ram + 0x2000, False, True),
        ("process stack", ram + 0x3000, True, True),
        ("last complete SRAM frame", ram + ram_size - 32, False, True),
        ("truncated SRAM frame", ram + ram_size - 28, True, False),
        ("unmapped stack", 0x30000000, False, False),
    ):
        cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M0)
        cpu.mem_map(flash, (len(raw) + 4095) & ~4095)
        cpu.mem_write(flash, raw)
        cpu.mem_map(ram, ram_size)
        cpu.mem_map(0x40058000, 4096)
        cpu.mem_write(chain, struct.pack("<I", stop | 1))
        cpu.mem_write(scratch, bytes([0xa5]) * 32)
        cpu.reg_write(UC_ARM_REG_LR, 0xfffffffd if use_psp else 0xfffffff9)
        cpu.reg_write(UC_ARM_REG_PSP if use_psp else UC_ARM_REG_MSP, stack)
        pc, lr = flash + 0x50a, flash + 0x84b
        if valid:
            cpu.mem_write(stack, struct.pack("<8I", 1, 2, 3, 4, 12, lr, pc, 0x01000000))
        cpu.emu_start(entry | 1, stop, count=120)
        registers = struct.unpack("<8I", cpu.mem_read(scratch, 32))
        expected = (0xa5a5a5a5, 0x56534631, pc if valid else 0, lr if valid else 0,
                    *([0xa5a5a5a5] * 4))
        if registers != expected or (cpu.reg_read(UC_ARM_REG_PC) == stop) != valid:
            raise ValueError(f"{label}: scratch or chained handler mismatch {registers}")
        print(f"PASS {label}, scratch record and SDK-reserved registers")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("symbols_dir", type=Path)
    check(parser.parse_args().symbols_dir)
