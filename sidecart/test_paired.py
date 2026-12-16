"""Paired CLI failure paths using private directories and real named pipes."""
from contextlib import ExitStack
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from . import control, gem_control


class PairedTests(unittest.TestCase):
    def setUp(self):
        self.resources = ExitStack()
        self.addCleanup(self.resources.close)
        self.root = Path(self.resources.enter_context(tempfile.TemporaryDirectory()))

    def command(self, first, second, module=control, action="state"):
        result = subprocess.run([sys.executable, "-B", module.__file__, "--links",
                                 first, second, action],
                                capture_output=True, text=True, timeout=6)
        self.assertNotEqual(result.returncode, 0)
        self.assertNotIn("Traceback", result.stderr)
        self.assertNotIn("Selected relay", result.stderr)
        self.assertEqual(result.stdout, "")
        return result.stderr

    def test_missing_and_unattached(self):
        inactive = self.root / "unattached"
        inactive.mkdir(mode=0o700)
        for channel in ("input", "output"):
            os.mkfifo(inactive / channel, 0o600)
        missing = self.root / "missing"
        error = self.command(missing, inactive)
        self.assertIn("no responding cartridge relay", error)
        for path in (missing, inactive):
            self.assertIn(str(path), error)

    def test_unsafe_alternate_blocks_input_on_primary(self):
        private = self.root / "first"
        private.mkdir(mode=0o700)
        for channel in ("input", "output"):
            os.mkfifo(private / channel, 0o600)
            fd = os.open(private / channel, os.O_RDWR | os.O_NONBLOCK)
            self.resources.callback(os.close, fd)
            if channel == "input":
                reader = fd
        shared = self.root / "second"
        shared.mkdir()
        shared.chmod(0o750)
        self.assertIn("private directory", self.command(private, shared))
        with self.assertRaises(BlockingIOError):
            os.read(reader, 512)

    def test_same_endpoint(self):
        self.assertIn("two different", self.command(self.root, self.root))

    def test_radio_requires_explicit_usb(self):
        error = self.command(self.root / "usb", self.root / "wifi", gem_control, "signal")
        self.assertIn("requires a USB link", error)
