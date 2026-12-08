"""Exercise the linked RP2040 ROM3 queue and decoder with a modeled DMA producer."""
import argparse
from pathlib import Path
import struct

from elftools.elf.elffile import ELFFile
from unicorn.arm_const import UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2

from sidecart.linux.check_arm_runtime import Firmware


class Rom3:
    def __init__(self, elf):
        self.fw = Firmware(elf)
        self.cpu = self.fw.cpu
        self.cpu.mem_map(0x50000000, 0x1000)  # DMA channel zero
        self.cpu.mem_map(0x40054000, 0x1000)  # RP2040 TIMER
        self.cpu.mem_write(self.fw.symbols["commInitialized"], b"\x01")
        self.cpu.mem_write(self.fw.symbols["commDmaChannel"], bytes(4))
        self.fw.replace_service("__wrap_memcpy", self.rom_memcpy)
        self.fw.replace_service("blink_activityPulse", lambda: 0)
        self.fw.call("chandler_init", 0)
        self.rom = self.fw.symbols["__rom_in_ram_start__"]
        with elf.open("rb") as stream:
            ring, = ELFFile(stream).get_section_by_name(".symtab").get_symbol_by_name("commRing")
            self.ring_words = ring["st_size"] // 2
        self.written = 0
        self.queue(())

    def rom_memcpy(self):
        # The SDK dispatches memcpy to the RP2040 boot ROM, outside the ELF.
        dest, src, size = (self.cpu.reg_read(reg) for reg in
                           (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2))
        self.cpu.mem_write(dest, bytes(self.cpu.mem_read(src, size)))
        return dest

    def queue(self, words):
        for word in words:
            # DMA samples the address from the middle of ROM3.
            address = self.fw.symbols["commRing"] + (self.written % self.ring_words) * 2
            self.cpu.mem_write(address, struct.pack("<H", word ^ 0x8000))
            self.written += 1
        self.cpu.mem_write(0x50000008, struct.pack("<I", 0xffffffff - self.written))

    def poll(self, micros):
        self.cpu.mem_write(0x40054028, struct.pack("<I", micros & 0xffffffff))
        self.fw.call("chandler_loop", 0)

    def expect(self, token, sequence, step):
        ack = struct.unpack("<II", self.cpu.mem_read(self.rom + 0x8200, 8))
        if ack != (token, sequence):
            raise RuntimeError(f"{step}: expected {(token, sequence)}, read {ack}")


def close_frame(token):
    body = [0x043e, 6, token >> 16, token & 0xffff, 0x4000]
    return [0xabcd, *body, sum(body) & 0xffff]


def check_ring(elf):
    bus = Rom3(elf)
    start_token = 0x31410000
    frame_words = len(close_frame(start_token))
    sequence = 0
    micros = 0
    for split_polls in (False, True):
        cuts = set()
        # Cover every possible placement of a frame across the ring boundary.
        # The Atari waits for the previous acknowledgement before sending another.
        for _ in range(bus.ring_words):
            sequence += 1
            token = start_token + sequence
            frame = close_frame(token)
            remaining = bus.ring_words - bus.written % bus.ring_words
            if remaining < frame_words:
                cuts.add(remaining)
                if split_polls:
                    bus.queue(frame[:remaining])
                    bus.poll(micros)
                    bus.expect(token - 1, sequence - 1, f"incomplete frame {sequence}")
                    frame = frame[remaining:]
                    # The continuation is queued while the consumer is delayed.
                    micros += 16657
            bus.queue(frame)
            bus.poll(micros)
            bus.expect(token, sequence, f"frame {sequence}")
            micros += 250
        if cuts != set(range(1, frame_words)):
            raise RuntimeError(f"missing ring boundary placements, observed {sorted(cuts)}")
    print(f"PASS {sequence} consecutive ROM3 acknowledgements through the {bus.ring_words}-word "
          f"DMA ring, including all {frame_words - 1} frame cuts in both one poll and two polls")


def check(elf):
    bus = Rom3(elf)
    first, delayed, abandoned, final = 0x12345678, 0xabcd3456, 0x456789ab, 0x76543210
    start = 0xffffe000
    bus.queue(close_frame(first))
    bus.poll(start - 500)
    bus.expect(first, 1, "ordinary frame")

    frame = close_frame(delayed)
    bus.queue(frame[:3])
    bus.poll(start)
    bus.queue(frame[3:])
    # The words are already present. Only the consumer runs late, across wrap.
    bus.poll(start + 16657)
    bus.expect(delayed, 2, "queued continuation")

    frame = close_frame(abandoned)
    idle_start = 0xfffff000  # A later counter wrap during a genuine idle gap.
    bus.queue(frame[:4])
    bus.poll(idle_start)
    bus.poll(idle_start + 11000)
    bus.queue(frame[4:])
    bus.poll(idle_start + 11001)
    bus.expect(delayed, 2, "abandoned frame")
    frame[-1] ^= 1
    bus.queue(frame)
    bus.poll(37000)
    bus.expect(delayed, 2, "checksum mismatch")

    frame = close_frame(final)
    bus.queue(frame[:4])
    bus.poll(38000)
    bus.poll(47999)
    bus.queue(frame[4:])
    bus.poll(48000)
    bus.expect(final, 3, "first complete frame after recovery")
    print("PASS linked DMA reader and ROM3 acknowledgements for queued, idle, checksum and wrap cases")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("--ring", action="store_true", help="also exercise complete DMA ring revolutions")
    args = parser.parse_args()
    check(args.elf)
    if args.ring:
        check_ring(args.elf)
