"""Exercise the optional frame encoder using the real Pico C source on Linux."""
import ctypes as ct
import json
import tempfile
import unittest

from . import test_diagnostics
from .debug_log import DriveHistory


class TrapFrameTest(unittest.TestCase):
    options = ()

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.lib = test_diagnostics.DriveHistoryTest().library(
            self.temp.name, "-DVS_RUNTIME_WATCHDOG", "-DVS_WIFI_SIGNAL", "-DVS_TRAP_CHECK",
            *self.options)
        self.lib.diag_guard_frame.argtypes = [ct.POINTER(ct.c_uint16), ct.c_uint, ct.c_int]
        self.lib.diag_pterm_owner.argtypes = [ct.c_uint32]

    def encode(self, payload, size=20, is_exit=False):
        # CPU registers travel low word first, unlike the exception record.
        words = [word for value in payload for word in (value & 65535, value >> 16)]
        self.lib.diag_guard_frame((ct.c_uint16 * len(words))(*words), size, is_exit)

    def page(self, position):
        text = f'{{"diag":2,"after":{position}}}\n'.encode("ascii")
        buf = ct.create_string_buffer(656)
        buf[640:] = bytes([0xa5] * 16)
        length = self.lib.diag_line(text, len(text), 0, 1, buf)
        self.assertTrue(0 < length < 640)
        self.assertEqual(buf[640:], bytes([0xa5] * 16))
        self.assertEqual(buf[length-1:length+1], b"\n\0")
        self.assertEqual(self.lib.diag_line(text, len(text), 0, 0, buf), 0)
        return json.loads(buf[:length])

    def test_missing_short_mistagged_and_unrelated_payloads(self):
        fields = (0x47525231, 0x84c02, 0x0300003d, 0x88244)
        self.encode(fields)
        self.lib.diag_drive_call(0x43d, 1)
        self.encode(fields)
        self.lib.diag_drive_call(0x482, 2)
        for size in [0, 8, 16, 18, 22, 124]:
            self.encode(fields, size)
        self.encode((0x47525230, *fields[1:]))
        self.lib.diag_drive_call(0x44c, 3)
        self.encode(fields, is_exit=True)
        self.lib.diag_pterm_owner(0xa656)
        self.encode(fields, is_exit=True)
        self.assertNotIn("frames", self.page(0))

    def test_every_offset_and_history_wrap(self):
        expected = {}
        for i in range(301):
            kind = (1 if i >= 284 else i % 4) if i % 41 < 18 or i >= 284 else 0
            tag = (0, 0xffffffff-i, 0x47525231, 0x47455231)[kind]
            command = (0x43d, 0x44c, 0x482, 0x482)[kind]
            self.lib.diag_drive_call(command, 0xffffffff)
            if kind:
                if kind == 1:
                    self.lib.diag_pterm_owner(tag)
                self.encode([tag, 0xffffffff-i, 0xffffffff, 0xffffffff], is_exit=kind==1)
                expected[i] = [kind, 0xffffffff-i, 65535, 65535, 0xffffffff]
        history = DriveHistory()
        cursor = history.request_after(dict(diag=1, drive_seq=301))
        observed = {}
        while cursor is not None:
            row = self.page(cursor)
            self.assertEqual(row["lost"], 173 if cursor == 0 else 0)
            start = cursor + row["lost"]
            self.assertEqual(row["through"], start+len(row["calls"]))
            self.assertGreater(row["through"], cursor)
            for offset, *frame in row.get("frames", []):
                self.assertLess(offset, len(row["calls"]))
                self.assertEqual(row["calls"][offset][1], 0x44c if frame[0]==1 else 0x482)
                self.assertNotIn(start+offset, observed)
                observed[start+offset] = frame
            cursor = history.request_after(row)
        self.assertEqual(history.cursor, 301)
        self.assertEqual(observed, {i: f for i, f in expected.items() if i >= 173})

    def test_status_guard_notification(self):
        guard = (0x47535231, 0x849b8, 0x8300003d, 0x85dc)
        for command, value in ((0x43d, guard), (0x482, (*guard[:2], 0x0300003d, 0x85dc)),
                               (0x482, (*guard[:2], 0x8300003e, 0x85dc)), (0x482, guard)):
            self.lib.diag_drive_call(command, 17)
            self.encode(value)
        row = self.page(0)
        self.assertEqual(row["through"], 4)
        if "-DVS_IDLE_GUARD" in self.options:
            self.assertEqual(row["frames"], [[3, 4, 0x849b8, 0x8300, 0x3d, 0x85dc]])
        else:
            self.assertNotIn("frames", row)


class IdleFrameTest(TrapFrameTest):
    options = ("-DVS_IDLE_GUARD",)
