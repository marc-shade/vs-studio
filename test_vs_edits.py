"""Test VS editing via the MIDI byte stream and the effect resource on the distribution disk."""

import io
import json
import struct
import subprocess
import unittest
import wave
from pathlib import Path

from fx_catalog import CATALOG
from virtual_audio import pack, unpack
from virtual_vs_midi import Recorder


def dt(address, payload, command=0x12):
    body = bytes(address) + bytes(payload)
    return (
        b"\xf0\x41\x10\x00\x0e"
        + bytes([command])
        + body
        + bytes([-sum(body) & 127, 247])
    )


class Editing(unittest.TestCase):
    def setUp(self):
        image = io.BytesIO()
        with wave.open(image, "wb") as out:
            out.setparams((2, 2, 8000, 0, "NONE", "not compressed"))
            out.writeframes(
                b"".join(struct.pack("<hh", i - 160, 1000 + i) for i in range(320))
            )
        image.seek(0)
        self.wav = wave.open(image, "rb")
        self.addCleanup(self.wav.close)
        self.replies = []
        self.now = 0.0
        self.vs = Recorder(
            self.replies.append, clock=lambda: self.now, meter_wav=self.wav
        )

    def command(self, cmd, params=b""):
        self.replies.clear()
        self.vs.feed(dt((5, 0, 0), bytes([cmd]) + params))
        self.assertTrue(self.replies)
        for r in self.replies:
            self.assertEqual(r[:9], bytes.fromhex("f0 41 10 00 0e 12 05 00 00"))
            self.assertEqual(sum(r[6:-1]) & 127, 0)
        return [r[9:-2] for r in self.replies]

    def samples(self, track, start, blocks):
        replies = self.command(
            11, pack(track, 2) + pack(start, 4) + pack(blocks, 4) + pack(68, 2)
        )
        self.assertEqual(replies[-1], b"\x41\0")
        for i, r in enumerate(replies[:-1]):
            self.assertEqual(r[:5], b"\x44" + pack(track, 2) + pack(i, 2))
        stream = b"".join(r[5:] for r in replies[:-1])
        values = [unpack(stream[i : i + 3]) for i in range(0, len(stream), 3)]
        return [v - 65536 if v >= 32768 else v for v in values]

    def test_copy_move_insert_cut_erase_swap_undo_redo(self):
        span = pack(2, 4) + pack(4, 4)
        original = list(range(-128, -96))
        self.assertEqual(self.samples(0, 2, 2), original)
        copy = span + pack(2, 4) + pack(0, 4) + bytes([2, 0, 0, 1, 0, 0, 0, 1])
        self.assertEqual(self.command(20, copy), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 4), original * 2)
        common = pack(0, 4) + pack(2, 4) + bytes([0, 1, 0, 1])
        self.assertEqual(self.command(23, common), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 4), [0] * 32 + original)
        self.assertEqual(self.command(24, common), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 2), original)
        self.assertEqual(self.command(25, common), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 2), [0] * 32)
        self.assertEqual(self.command(2, pack(1, 3)), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 2), original)
        self.assertEqual(self.command(3), [b"\x40"])
        self.assertEqual(self.samples(1, 0, 2), [0] * 32)
        move = span + pack(2, 4) + pack(0, 4) + bytes([0, 0, 1, 0, 1, 0, 2])
        self.assertEqual(self.command(21, move), [b"\x40"])
        self.assertEqual(self.samples(2, 0, 2), original)
        self.assertEqual(self.samples(1, 2, 2), [0] * 32)
        self.assertEqual(self.command(22, bytes([0, 1, 0, 2, 0, 3])), [b"\x40"])
        self.assertEqual(self.samples(3, 0, 2), original)
        self.assertEqual(self.samples(2, 0, 2), [0] * 32)
        self.assertEqual(self.command(20, copy[:-1]), [b"\x41\4"])
        self.assertEqual(self.samples(3, 0, 2), original)

    def test_punch_records_routed_input_pcm_to_armed_take(self):
        self.vs.feed(dt((2, 9, 32), [1, 1]))  # Both input channels to recording bus 1
        self.vs.feed(dt((2, 0, 16), [2]))  # V-Track 3
        self.vs.feed(bytes([0xB0, 3, 64]))  # Arm track 1
        self.vs.feed(bytes.fromhex("f0 7f 10 06 06 f7"))
        self.assertEqual(
            self.command(25, pack(0, 4) + pack(2, 4) + bytes([0, 1, 0, 2])), [b"\x41\1"]
        )
        self.now = 0.004  # 32 PCM frames at 8 kHz
        self.vs.feed(bytes.fromhex("f0 7f 10 06 07 f7"))
        self.vs.feed(bytes.fromhex("f0 7f 10 06 01 f7"))
        self.assertEqual(self.samples(2, 0, 2), [840 + 2 * i for i in range(32)])
        self.assertEqual(self.samples(2, 2, 1), [0] * 16)
        self.assertEqual(self.samples(0, 0, 1), list(range(-160, -144)))

    def test_effect_insert_ranges_all_units_and_channels(self):
        # Independent addresses from the printed track and master tables.
        units = ((3, 0x20, 0x16), (4, 0x00, 0x19), (4, 0x60, 0x1C), (5, 0x40, 0x1F))
        count = 0
        for bank, base, master in units:
            fields = []
            for channel in range(26):
                for field in range(3):
                    carry, offset = divmod(base + channel + field * 32, 128)
                    fields.append(((2, bank + carry, offset), 4 if field == 0 else 8))
            fields.extend(((2, 17, master + f), 1 if f == 0 else 8) for f in range(3))
            for addr, high in fields:
                for requested, expected in ((high, high), (high + 1, high), (0, 0)):
                    self.vs.feed(dt(addr, [requested]))
                    self.replies.clear()
                    self.vs.feed(dt(addr, [0, 0, 1], 0x11))
                    self.assertEqual(self.replies, [dt(addr, [expected])], (addr, requested))
                count += 1
        print(f"Read back upper, out-of-range and zero writes at {count} insert addresses.")

    def test_disk_fx_fields_at_both_wire_limits(self):
        disk = Path(__file__).with_name("VSTUDIO.ST")
        resource = subprocess.check_output(["mtype", "-i", disk, "::VSTUDIO.RSC"])
        self.assertEqual(resource[:4], b"FX01")
        catalog = json.loads(CATALOG.read_text())
        count = 0
        for alg, group in enumerate(catalog):
            self.vs.feed(dt((4, 0, 0), [0, alg]))
            name, offset, n = struct.unpack_from(">HHH", resource, 4 + 6 * alg)
            self.assertEqual(resource[name:].split(b"\0", 1)[0].decode(), group["name"])
            self.assertEqual(n, len(group["fields"]))
            for i in range(n):
                addr, width, lo, hi, name = struct.unpack_from(
                    ">BBhhH", resource, offset + 8 * i
                )
                self.assertEqual(
                    [addr, width, lo, hi, resource[name:].split(b"\0", 1)[0].decode()],
                    group["fields"][i],
                )
                a = (4, 0, addr & ~1)
                for limit in (hi, lo):
                    self.replies.clear()
                    self.vs.feed(dt(a, [0, 0, 2], 0x11))
                    pair = bytearray(self.replies[0][9:11])
                    if width == 1:
                        pair[addr % 2] = limit & 127
                    else:
                        pair[:] = pack(limit & 16383, 2)
                    self.vs.feed(dt(a, pair))
                    self.assertTrue(
                        self.vs.log[-1][2].startswith("Write"), (alg, addr, limit)
                    )
                    self.replies.clear()
                    self.vs.feed(dt(a, [0, 0, 2], 0x11))
                    self.assertEqual(self.replies, [dt(a, pair)])
                count += 1
        print(
            f"Read {count} parameter records from the floppy and exercised both limits over MIDI."
        )
        self.assertEqual(len(catalog), 36)


if __name__ == "__main__":
    unittest.main()
