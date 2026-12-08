"""Check the linked Pico allocator and station retry policy on a Cortex-M0."""

import argparse
from pathlib import Path

from elftools.elf.elffile import ELFFile
from unicorn import Uc, UC_ARCH_ARM, UC_HOOK_CODE, UC_MODE_MCLASS, UC_MODE_THUMB
from unicorn.arm_const import (
    UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_SP, UC_CPU_ARM_CORTEX_M0,
)


class Firmware:
    def __init__(self, elf):
        self.cpu = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        self.cpu.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M0)
        self.cpu.mem_map(0x10000000, 0x200000)
        self.cpu.mem_map(0x20000000, 0x42000)
        with elf.open("rb") as stream:
            binary = ELFFile(stream)
            self.symbols = {s.name: s["st_value"] for s in binary.get_section_by_name(".symtab").iter_symbols()}
            for section in binary.iter_sections():
                if section["sh_flags"] & 2 and section["sh_size"] and section["sh_type"] != "SHT_NOBITS":
                    self.cpu.mem_write(section["sh_addr"], section.data())
        self.cpu.reg_write(UC_ARM_REG_SP, self.symbols["__StackTop"])

    def call(self, name, argument):
        stop = 0x101ffff0
        self.cpu.reg_write(UC_ARM_REG_LR, stop | 1)
        self.cpu.reg_write(UC_ARM_REG_R0, argument)
        self.cpu.emu_start(self.symbols[name] | 1, stop, count=10000)
        if self.cpu.reg_read(UC_ARM_REG_PC) != stop:
            raise RuntimeError(f"{name} did not return")
        return self.cpu.reg_read(UC_ARM_REG_R0)

    def replace_service(self, name, result):
        def callback(cpu, address, size, user_data):
            cpu.reg_write(UC_ARM_REG_R0, result() & 0xffffffff)
            cpu.reg_write(UC_ARM_REG_PC, cpu.reg_read(UC_ARM_REG_LR))
        pc = self.symbols[name] & ~1
        self.cpu.hook_add(UC_HOOK_CODE, callback, begin=pc, end=pc)


def check_heap(fw):
    start = fw.call("_sbrk", 0)
    rom = fw.symbols["__rom_in_ram_start__"]
    if start != fw.symbols["__end__"] or start >= rom:
        raise ValueError("unexpected initial heap position")
    if fw.call("_sbrk", rom - start) != start or fw.call("_sbrk", 0) != rom:
        raise ValueError("usable RAM below the cartridge ROM was unavailable")
    if fw.call("_sbrk", 1) != 0xffffffff or fw.call("_sbrk", 0) != rom:
        raise ValueError("linked heap granted space inside the live cartridge ROM")
    print(f"PASS linked heap uses {rom - start} bytes and stops at {rom:#010x}")


def check_join(fw):
    # Model SD provisioning as completed. Only the two radio operations are
    # replaced along with the SDK boot ROM memset. No radio MMIO is mapped.
    fw.cpu.mem_write(fw.symbols["has_key"], b"\x01")
    attempts = []
    starts = []

    def init():
        attempts.append(now)
        return -1 if len(attempts) == 1 else 0

    def start():
        starts.append(now)
        return 0

    def rom_memset():
        dest = fw.cpu.reg_read(UC_ARM_REG_R0)
        fill = fw.cpu.reg_read(UC_ARM_REG_R1) & 0xff
        fw.cpu.mem_write(dest, bytes([fill]) * fw.cpu.reg_read(UC_ARM_REG_R2))
        return dest

    fw.replace_service("__wrap_memset", rom_memset)
    fw.replace_service("network_wifiInit", init)
    fw.replace_service("network_wifiStaConnectStart", start)
    first = 0xffffff00
    for elapsed in (0, 1, 1000, 29999, 30000):
        now = (first + elapsed) & 0xffffffff
        fw.call("wifi_control_tick", now)
    expected = [first, (first + 30000) & 0xffffffff]
    if attempts != expected or starts != expected[1:]:
        raise ValueError(f"station recovery expected {expected}, saw init={attempts}, join={starts}")
    print("PASS transient radio initialization failure retried at 30 seconds across timer wrap")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("check", choices=("heap", "station"))
    args = parser.parse_args()
    (check_heap if args.check == "heap" else check_join)(Firmware(args.elf))
