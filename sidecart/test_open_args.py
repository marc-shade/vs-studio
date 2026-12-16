"""Check both sides of the optional GEMDOS argument diagnostic."""
import unittest

from . import test_trap_frames
from .trap_records import decode


class OpenArguments(test_trap_frames.TrapFrameTest):
    options = ("-DVS_IDLE_GUARD", "-DVS_OPEN_ARGS")

    def record(self, tag, sr_opcode, address, length=20, command=0x482):
        self.lib.diag_drive_call(command, 300)
        self.encode((tag, 0x8d1c0, sr_opcode, address), length)

    def test_read_only_selection_and_refusal(self):
        self.record(0x47415231, 0x0300003d, 0x90a4c)
        self.record(0x47414531, 0x0300ffff, 0x90a4c)
        page = self.page(0)
        self.assertEqual(page["frames"], [[0, 5, 0x8d1c0, 0x300, 0x3d, 0x90a4c],
                                          [1, 6, 0x8d1c0, 0x300, 0xffff, 0x90a4c]])
        decoded = decode(page)
        self.assertEqual([r["event"] for r in decoded], ["open_args_selected", "open_args_refused"])
        self.assertEqual([r["argument_address"] for r in decoded], ["00090a4c"]*2)
        for frame, field, value in ((0, 3, 0x2300), (0, 4, 0x3e), (0, 5, 0x7fe),
                                    (0, 5, 0x90a4d), (0, 5, 0xffffa), (1, 4, 0x3d)):
            with self.subTest(frame=frame, field=field, value=value), self.assertRaises(ValueError):
                row = page["frames"][frame].copy()
                row[field] = value
                decode(dict(page, frames=[row]))

    def test_invalid_corrections_leave_only_the_drive_log(self):
        for bad in (0x7fe, 0x801, 0xffffa, 0x80000000):
            self.record(0x47415231, 0x0300003d, bad)
        self.record(0x47415231, 0x0300003d, 0x90a4c, 18)
        self.record(0x47415231, 0x0300003d, 0x90a4c, command=0x43d)
        self.record(0x47415231, 0x2300003d, 0x90a4c)
        self.record(0x47415231, 0x0300003e, 0x90a4c)
        self.record(0x47414531, 0x0300003d, 0x90a4c)
        page = self.page(0)
        self.assertEqual(page["through"], 9)
        self.assertNotIn("frames", page)


class Baseline(test_trap_frames.TrapFrameTest):
    options = ("-DVS_IDLE_GUARD",)

    def test_legacy_build_leaves_new_tags_uninterpreted(self):
        for tag, op in ((0x47415231, 0x0300003d), (0x47414531, 0x0300ffff)):
            self.lib.diag_drive_call(0x482, 1)
            self.encode((tag, 0x8d1c0, op, 0x90a4c))
        self.assertNotIn("frames", self.page(0))


if __name__ == "__main__":
    unittest.main()
