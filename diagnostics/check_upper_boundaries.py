"""Check the final 68000 launchers with actual TOS layouts and explicit boundary cases."""
import argparse
from pathlib import Path
import struct

from unicorn import Uc, UC_ARCH_M68K, UC_HOOK_CODE, UC_MODE_BIG_ENDIAN
from unicorn.m68k_const import (UC_CPU_M68K_M68000, UC_M68K_REG_A0, UC_M68K_REG_A1,
                                UC_M68K_REG_A7, UC_M68K_REG_PC, UC_M68K_REG_SR)

from .build_checked_upper import ACC_GAP, STUDIO_TARGET, image


def unique(data, pattern):
    key = bytes.fromhex(pattern)
    if data.count(key) != 1:
        raise ValueError("need an unambiguous linked instruction")
    return data.index(key)


def exercise(raw, supplied, accessory):
    artifact, config = image(raw, accessory)
    if artifact != supplied:
        raise ValueError("input differs from the rebuilt comparison")
    code = artifact[28:28+config["loader"]]
    body = artifact[28+len(code):-4]
    bss = config["bss_bytes"]
    jump = unique(code, "4ed3 43fa")
    refused = unique(code, "4ffa 030a 2f09" if accessory else "2f09 3f3c 0009 4e41")
    checked = unique(code, "4a5a 6600")
    cases = ["initial", "other", "self", "text", "textlen", "data", "datalen",
             "bss", "small", "payload", "after-copy", "no-room", "last-word", "exact"]
    if accessory:
        cases.extend(["below", "over", "size-wrap"])
    else:
        cases.extend(["collision", "stack", "tiny"])
    for case in cases:
        first = 0xf148 if accessory else 0x92076
        if case == "other":
            first = 0x17948 if accessory else 0x26876
        elif case == "below":
            first = 0x80000 - ACC_GAP - 2
        elif case == "over":
            first = 0x100000 - ACC_GAP - len(body) - bss + 2
        elif case == "collision":
            first = STUDIO_TARGET - len(code) - len(body) + 2
        pd = first - 256
        dest = first + ACC_GAP if accessory else STUDIO_TARGET
        end = dest + len(body) + bss
        limit = 0xf8000
        if case in ("small", "exact"):
            limit = end + (0 if accessory else 8192) - (2 if case == "small" else 0)
        if case == "over":
            limit = end
        sp = end if case == "stack" else 0xf7ff8
        initial = bytearray([0xa5]) * 0x100000
        # GEMDOS places the basepage behind the return address for a PRG.
        # An ACC gets A0 only. A7 need not be usable in the ACC loader.
        if accessory:
            sp = 0
        else:
            struct.pack_into(">I", initial, sp+4, pd)
        info = [pd, limit, first, len(code), first + len(code), len(body),
                first + len(code) + len(body), config["reserved"]]
        if case in ("self", "text", "textlen", "data", "datalen", "bss"):
            idx = dict(self=0, text=2, textlen=3, data=4, datalen=5, bss=6)[case]
            info[idx] += 2
        if case == "no-room":
            info[1] = info[6]
        if case == "size-wrap":
            info[7] = 0xfffffff0
        if case == "tiny":
            info[1] = 4096
        struct.pack_into(">8I", initial, pd, *info)
        initial[first:first+len(code)+len(body)] = code + body
        if case == "payload":
            initial[first + len(code) + (0xcfa if accessory else 0x2dcc)] ^= 0x40
        cpu = Uc(UC_ARCH_M68K, UC_MODE_BIG_ENDIAN)
        cpu.ctl_set_cpu_model(UC_CPU_M68K_M68000)
        cpu.mem_map(0, 0x100000)
        cpu.mem_write(0, bytes(initial))
        cpu.reg_write(UC_M68K_REG_SR, 0x0300)
        cpu.reg_write(UC_M68K_REG_A0, pd if accessory else 0)
        cpu.reg_write(UC_M68K_REG_A7, sp)

        def halt(engine, _pc, _size, _ctx):
            engine.emu_stop()

        def corrupt(engine, _pc, _size, _ctx):
            target = end-2 if case == "last-word" else dest+len(body)
            engine.mem_write(target, b"\x40\x00")

        for address in (first + jump, first + refused):
            cpu.hook_add(UC_HOOK_CODE, halt, begin=address, end=address)
        if case in ("after-copy", "last-word"):
            cpu.hook_add(UC_HOOK_CODE, corrupt, begin=first+checked, end=first+checked)
        cpu.emu_start(first, 0x100000, count=1100000)
        pc = cpu.reg_read(UC_M68K_REG_PC)
        final = bytes(cpu.mem_read(0, 0x100000))
        wanted = bytearray(initial)
        good = case in ("initial", "other", "exact")
        allowed_copy = good or case in ("payload", "after-copy", "last-word")
        if allowed_copy:
            wanted[dest:end] = initial[first+len(code):first+len(code)+len(body)] + bytes(bss)
        if case in ("after-copy", "last-word"):
            at = end-2 if case == "last-word" else dest+len(body)
            wanted[at:at+2] = b"\x40\x00"
        if good:
            if pc != first+jump or cpu.reg_read(UC_M68K_REG_A7) != sp:
                raise ValueError(f"{case} refused or moved stack at {pc:#x}")
            if accessory:
                if cpu.reg_read(UC_M68K_REG_A0) != pd:
                    raise ValueError("ACC lost its basepage")
            else:
                text_end = dest + config["text_bytes"]
                struct.pack_into(">5I", wanted, pd+12, text_end-first, text_end,
                                 len(body)-config["text_bytes"], dest+len(body), bss)
        else:
            label = cpu.reg_read(UC_M68K_REG_A1)
            text = final[label:label+112].split(b"\0", 1)[0]
            tag = b"CRC" if case == "payload" else (
                (b"BSS" if accessory else b"zero") if allowed_copy else
                (b"NO RAM" if accessory else b"Insufficient"))
            if pc != first+refused or tag not in text:
                raise ValueError(f"{case} did not refuse correctly at {pc:#x}, label {text!r}")
        if final != wanted:
            mismatch = next(i for i in range(len(final)) if final[i] != wanted[i])
            raise ValueError(f"{case} unexpected RAM at {mismatch:#x}")
        print("ACC" if accessory else "PRG", case, "jump" if good else "refused", hex(pc))
    return len(cases)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("drive", type=Path)
    p.add_argument("built", type=Path)
    args = p.parse_args()
    total = exercise((args.drive/"GEMCTL.ACC").read_bytes(), (args.built/"GEMHI.ACC").read_bytes(), True)
    total += exercise((args.drive/"VSSTUDIO/VSTUDIO.PRG").read_bytes(),
                      (args.built/"GUARD.PRG").read_bytes(), False)
    print("PASS", total, "linked 68000 paths and whole-memory comparisons before jump or refusal")
