"""Run the linked Pico USB radio parser, offline reply and label code on Cortex-M0."""
import argparse
import json
from pathlib import Path
import secrets

from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3

from .check_arm_runtime import Firmware


def check(elf, samples):
    fw = Firmware(elf)
    cpu = fw.cpu
    read = cpu.reg_read

    # The SDK dispatches memset and integer division to hardware outside the
    # linked ELF. Leave the actual parser, formatter and radio state intact.
    def rom_memset():
        dest = read(UC_ARM_REG_R0)
        cpu.mem_write(dest, bytes([read(UC_ARM_REG_R1) & 255]) * read(UC_ARM_REG_R2))
        return dest

    def divide():
        quotient, remainder = divmod(read(UC_ARM_REG_R0), read(UC_ARM_REG_R1))
        cpu.reg_write(UC_ARM_REG_R1, remainder)
        return quotient

    fw.replace_service("__wrap_memset", rom_memset)
    fw.replace_service("__wrap___aeabi_uidiv", divide)
    request = fw.symbols["__end__"]
    output = request + 512
    guard = secrets.token_bytes(640)
    if output + len(guard) > fw.symbols["__rom_in_ram_start__"]:
        raise ValueError("test buffers would overlap cartridge ROM")

    def exchange(line, now):
        cpu.mem_write(request, line)
        cpu.mem_write(output, guard)
        cpu.reg_write(UC_ARM_REG_R1, len(line))
        cpu.reg_write(UC_ARM_REG_R2, now)
        cpu.reg_write(UC_ARM_REG_R3, output)
        size = fw.call("wifi_signal_request", request)
        data = bytes(cpu.mem_read(output, len(guard)))
        end = size + 1 if size else 0
        if end > len(data) or data[end:] != guard[end:]:
            raise ValueError("unexpected write past signal reply")
        if size and data[size - 1:size + 1] != b"\n\0":
            raise ValueError("invalid USB response terminator")
        return data[:size]

    token = secrets.token_hex(8)
    wire = f'{{"signal":"{token}"}}\n'.encode("ascii")
    for invalid in (wire[:-1], wire + b"\n", wire.replace(b"signal", b"sample"),
                    wire[:11] + b"F" + wire[12:], wire[:11] + b"x" + wire[12:]):
        if exchange(invalid, 1):
            raise ValueError("invalid radio command accepted")
    for now in (0xfffffffe, 1):
        data = json.loads(exchange(wire, now))
        if data != dict(signal=token, source="pico", result="offline", rssi_dbm=None,
                        quality=None, ms=now, sample_ms=0, retry_ms=0):
            raise ValueError(f"unexpected offline reply {data}")
    print("PASS linked ARM parser, offline USB replies across tick wrap, buffer bounds")
    if samples is not None:
        count = 0
        with samples.open() as records:
            for row in map(json.loads, records):
                dbm, label = row["rssi_dbm"], row["label"]
                if dbm is None and label is None:
                    continue
                if type(dbm) is not int or not -127 <= dbm < 0:
                    raise ValueError("invalid dBm in observation file")
                addr = fw.call("network_getSignalQualityLabel", dbm & 0xffffffff)
                actual = bytes(cpu.mem_read(addr, 32)).split(b"\0", 1)[0].decode("ascii")
                if actual != label:
                    raise ValueError(f"{dbm} dBm returned {actual!r}, expected {label!r}")
                count += 1
        if not count:
            raise ValueError("no observed signal levels")
        print(f"PASS linked ARM labels for {count} recorded readings")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--samples", type=Path, help="JSONL with rssi_dbm and label from Booster")
    args = parser.parse_args()
    check(args.elf, args.samples)
