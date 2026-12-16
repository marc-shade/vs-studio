"""Replay the actual GEMDRIVE Super entry with the TOS 1.00 startup frame.

Input files are read only. Capture RAM at the user dispatch in GEMDRIVE
(follow the $fd91e4 trap). The debugger cannot see the cartridge's dynamic
window, so supply the linked BOOT image and reconstruct its two runtime
slots from the original handler and the allocated, guarded stack in RAM.
"""
import argparse
from pathlib import Path
import struct

from unicorn import Uc, UC_ARCH_M68K, UC_HOOK_MEM_WRITE, UC_MODE_BIG_ENDIAN
from unicorn.m68k_const import (UC_CPU_M68K_M68000, UC_M68K_REG_A0, UC_M68K_REG_A7,
                                UC_M68K_REG_CR_USP, UC_M68K_REG_D0, UC_M68K_REG_D7,
                                UC_M68K_REG_PC, UC_M68K_REG_SR)


def u32(data, addr):
    return struct.unpack_from(">I", data, addr)[0]


def packed(value):
    return struct.pack(">I", value)


def locate(image, signature):
    code = bytes.fromhex(signature)
    if image.count(code) != 1:
        raise ValueError(f"need a unique linked instruction sequence {signature}")
    return image.index(code)


def check(image, tos, ram):
    if len(tos) != 0x30000 or len(ram) != 0x100000:
        raise ValueError("need the 192 KiB ROM and a 1 MiB Hatari RAM capture")
    start = locate(image, "0817 0005 6622 4e68 3010 0c40 0020")
    end = locate(image, "b07c 0057")
    handler = u32(image, locate(image, "0cb9 00fc 4cee")+6)
    load = image.index(bytes.fromhex("2039"), locate(image, "0cb9 00fc 4cee")+10, locate(image, "0cb9 00fc 4cee")+32)
    slot = u32(image, load+2)
    if not (0xfa1000 <= handler < 0xfa2a00 and 0xfa8000 <= slot < 0xfb0000):
        raise ValueError("invalid GEMDRIVE slots")
    usp, ssp = 0x6188, 0x4db2
    base = ram.find(b"MS03")
    if (ram[ssp:ssp+6] != bytes.fromhex("0300 00fd91e6")
            or ram[usp:usp+6] != bytes.fromhex("0020 0000618e")
            or base != u32(ram, 0x432) or ram[base+2052:base+2056] != b"AES3"):
        raise ValueError("need a pre-Super RAM capture at the recognized AES entry")
    frame = base + 2056 + 1024
    cases = {
        "captured": {}, "other handler": {handler: packed(0xfc4cf0)},
        "other caller": {ssp+2: packed(0xfd91e8)},
        "other stack": {usp+2: packed(0x6190)}, "query": {usp+2: packed(1)},
        "other trap": {usp: b"\x00\x19"}, "other ROM": {0x4f2: packed(0xe00000)},
        "long frame": {0x59e: b"\0\1"}, "bad low guard": {base: packed(0)},
        "bad high guard": {base+2052: packed(0)},
        "misaligned": {slot: packed(frame+1)}, "below memory": {slot: packed(frame-2)},
        "past memory": {slot: packed(u32(ram, 0x436)+2)},
        "underflow": {slot: packed(2)}, "no reservation": {slot: packed(0)},
        "other USP": {usp+16: ram[usp:usp+6]},
        "supervisor": {ssp: bytes.fromhex("2300"), ssp+6: ram[usp:usp+6]},
    }
    for p in (0xfc0000, 0xfc4d9c, 0xfc4da6, 0xfc4db6, 0xfd91de, 0xfd91e2, 0xfd91e6, 0xfd929a):
        cases[f"signature {p:x}"] = {p: packed(u32(tos, p-0xfc0000)^1)}

    for key, changes in cases.items():
        cpu = Uc(UC_ARCH_M68K, UC_MODE_BIG_ENDIAN)
        cpu.ctl_set_cpu_model(UC_CPU_M68K_M68000)
        cpu.mem_map(0, len(ram))
        cpu.mem_write(0, ram)
        cpu.mem_map(0xfa0000, 0x50000)
        cpu.mem_write(0xfa0000, image)
        cpu.mem_write(0xfc0000, tos)
        cpu.mem_write(handler, packed(0xfc4cee))
        cpu.mem_write(slot, packed(frame))
        for addr, data in changes.items():
            cpu.mem_write(addr, data)
        actual_usp = usp+16 if key == "other USP" else usp
        cpu.reg_write(UC_M68K_REG_SR, 0x2304)
        cpu.reg_write(UC_M68K_REG_A7, ssp)
        cpu.reg_write(UC_M68K_REG_CR_USP, actual_usp)
        protected = {r: 0x12340000+r for r in (*range(UC_M68K_REG_A0, UC_M68K_REG_A7),
                                              *range(UC_M68K_REG_D0+1, UC_M68K_REG_D7+1))}
        for reg, value in protected.items():
            cpu.reg_write(reg, value)
        if key != "supervisor":
            protected[UC_M68K_REG_A0] = actual_usp
        protected[UC_M68K_REG_A7] = ssp
        protected[UC_M68K_REG_CR_USP] = actual_usp
        protected[UC_M68K_REG_PC] = 0xfa0000+end
        changes_seen = []

        def store(uc, access, addr, width, value, context):
            if width == 4 and addr in (ssp-4, ssp-8) and 0xfa1000 <= value < 0xfa2a00:
                return
            changes_seen.append((addr, width, value))

        cpu.hook_add(UC_HOOK_MEM_WRITE, store)
        cpu.emu_start(0xfa0000+start, 0xfa0000+end, count=120)
        expected = [(usp+2, 4, base+2046)] if key == "captured" else []
        diff = {reg: cpu.reg_read(reg) for reg, val in protected.items() if cpu.reg_read(reg) != val}
        opcode = 0x19 if key == "other trap" else 0x20
        if changes_seen != expected or diff or cpu.reg_read(UC_M68K_REG_D0) & 0xffff != opcode:
            raise ValueError(f"{key}: writes {changes_seen}, register differences {diff}, expected {expected}")
    print(f"PASS {len(cases)} linked 68000 trap frames, only the AES user Super argument changed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("guest", "tos", "ram"):
        parser.add_argument(name, type=Path)
    args = parser.parse_args()
    check(args.guest.read_bytes(), args.tos.read_bytes(), args.ram.read_bytes())
