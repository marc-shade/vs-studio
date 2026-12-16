"""Replay drive pages retained by the combined and termination Hatari gates."""
import json
from pathlib import Path
import tempfile
import unittest

from .trap_records import decode, extract

# Unmodified pages from the 16 December bench. The first was a normal
# Studio exit. The second was an Fopen with a changed saved trace bit.
EXIT = {"diag": 2, "after": 531, "lost": 0, "calls": [[69670, 1100]],
        "pterm_owners": [[0, 632702]], "frames": [[0, 1, 633070, 768, 76, 718626]],
        "through": 532}
TRACE = {"diag": 2, "after": 90, "lost": 0, "calls": [[40883, 1085], [40883, 1154],
                                                      [41078, 1085], [41285, 1085]],
         "pterm_owners": [], "frames": [[1, 4, 577984, 33536, 61, 34268]], "through": 94}


class FrameRecordsTest(unittest.TestCase):
    def test_jsonl_and_archive(self):
        with tempfile.TemporaryDirectory() as d:
            path = Path(d) / "history"
            path.write_text(json.dumps([TRACE, EXIT], indent=2))
            changes, exit_record = list(extract(path))
            self.assertEqual(changes.pop("page"), 1)
            self.assertEqual(exit_record.pop("page"), 2)
            self.assertEqual(changes["saved_sr_address"], "000085dc")
            self.assertEqual(changes["seq"], 92)
            self.assertEqual(changes["sr"], "8300")
            self.assertEqual(exit_record["op"], "004c")
            self.assertEqual(exit_record["owner"], "0009a77e")
            self.assertEqual(exit_record["pc"], "0009a8ee")
            path.write_text(json.dumps({"message": TRACE})+"\n"+json.dumps(EXIT)+"\n")
            self.assertEqual(list(extract(path)), [dict(changes, line=1), dict(exit_record, line=2)])

    def test_bad_history_rejected(self):
        for page in (dict(EXIT, pterm_owners=[]), dict(TRACE, lost=1), dict(TRACE, through=93),
                     dict(EXIT, frames=EXIT["frames"] * 2), dict(EXIT, frames=[]),
                     dict(TRACE, frames=EXIT["frames"]), dict(TRACE, pterm_owners=[[0, 1]])):
            with self.subTest(page=page), self.assertRaises(ValueError):
                decode(page)

    def test_reject_bad_frame_fields(self):
        for i, bad in enumerate((4, 6, -1, 768, 60, 1 << 32)):
            fields = TRACE["frames"][0].copy()
            fields[i] = bad
            with self.subTest(field=i), self.assertRaises(ValueError):
                decode(dict(TRACE, frames=[fields]))
