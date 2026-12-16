"""Drive pages captured in the two 32-poll Hatari replays and the Studio exit test."""
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from .drive_window import summarize

# Signal 6 and Idle 1, 16 December 2026. Empty intervening history pages omitted.
PRIOR = (
    '{"diag":2,"after":85,"lost":0,"calls":[[41328,1100]],"pterm_owners":[[0,42582]],"through":86}',
    '{"diag":2,"after":86,"lost":0,"calls":[[41530,1100]],"pterm_owners":[[0,42582]],"through":87}',
    '{"diag":2,"after":87,"lost":0,"calls":[[41740,1085]],"pterm_owners":[],"through":88}',
)
GUARDED = (
    '{"diag":2,"after":84,"lost":0,"calls":[[40557,1154],[40561,1085]],"pterm_owners":[],'
    '"frames":[[0,2,577984,768,61,592460]],"through":86}',
    '{"diag":2,"after":86,"lost":0,"calls":[[40761,1154],[40762,1085]],"pterm_owners":[],'
    '"frames":[[0,2,577984,768,61,592460]],"through":88}',
    '{"diag":2,"after":88,"lost":0,"calls":[[40959,1085]],"pterm_owners":[],"through":89}',
)
TERMINATION = (
    '{"diag":2,"after":531,"lost":0,"calls":[[69670,1100]],"pterm_owners":[[0,632702]],'
    '"frames":[[0,1,633070,768,76,718626]],"through":532}',
)


class DriveWindow(unittest.TestCase):
    def window(self, lines, first=86, last=88):
        with TemporaryDirectory() as tmp:
            source = Path(tmp)/"pages.jsonl"
            source.write_text("\n".join(lines)+"\n")
            return summarize(source, first, last)

    def test_report_without_frame(self):
        seen = self.window(PRIOR)
        self.assertEqual(seen["codes"], {"044c": 2, "043d": 1})
        self.assertEqual(seen["frames"], {})
        self.assertEqual(seen["exit_owners"], {"0000a656": 2})
        self.assertEqual(seen["longest_exit_run"], 2)
        self.assertIsNone(seen["client_inputs_between_pages"])

    def test_exact_subrange(self):
        seen = self.window(GUARDED)
        self.assertEqual(seen["calls"], 3)
        self.assertEqual(seen["frames"], {"dispatch_recovered": 1})
        self.assertEqual(seen["codes"], {"043d": 2, "0482": 1})
        self.assertEqual(seen["exit_owners"], {})
        self.assertEqual(seen["longest_exit_run"], 0)

    def test_studio_exit_with_frame(self):
        seen = self.window(TERMINATION, 532, 532)
        self.assertEqual(seen["frames"], {"termination": 1})
        self.assertEqual(seen["exit_owners"], {"0009a77e": 1})

    def test_missing_repeated_or_wrong_range(self):
        for rows in (PRIOR[:1]+PRIOR[2:], PRIOR[1:], PRIOR[:2], PRIOR[:1]+PRIOR):
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                self.window(rows)
        with self.assertRaises(ValueError):
            self.window(PRIOR, 88, 86)

    def test_malformed_ownership_loss_and_timestamp(self):
        for change in (dict(pterm_owners=[[1, 42582]]), dict(lost=1),
                       dict(calls=[[40561, 1100]]), dict(through=88)):
            page = json.loads(PRIOR[1])
            page.update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.window((PRIOR[0], json.dumps(page), PRIOR[2]))

    def test_frame_opcode_disagreement(self):
        page = json.loads(TERMINATION[0])
        page["frames"][0][4] = 0x3d
        with self.assertRaises(ValueError):
            self.window([json.dumps(page)], 532, 532)
