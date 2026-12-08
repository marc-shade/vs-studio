"""Exercise the production diagnostic record encoder, including an overrun."""
import ctypes as ct
import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from .debug_log import DriveHistory


class DriveHistoryTest(unittest.TestCase):
    def library(self, temp, *flags):
        libpath = Path(temp) / "bridge.so"
        here = Path(__file__).resolve().parent
        subprocess.run(["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-shared", "-fPIC", *flags,
                        *(here / name for name in ("bridge.c", "gem_bridge.c", "diagnostics.c", "bench_bridge.c")),
                        "-o", libpath], check=True)
        lib = ct.CDLL(str(libpath))
        lib.diag_line.argtypes = [ct.c_char_p, ct.c_uint, ct.c_uint32, ct.c_int, ct.c_char_p]
        lib.diag_drive_call.argtypes = [ct.c_uint16, ct.c_uint32]
        return lib

    def test_pterm_owners_wrap_with_their_commands(self):
        with tempfile.TemporaryDirectory() as temp:
            lib = self.library(temp, "-DVS_RUNTIME_WATCHDOG")
            lib.diag_pterm_owner.argtypes = [ct.c_uint32]
            for seq in range(160):
                if seq >= 144 or seq % 3 == 0:
                    lib.diag_drive_call(0x044c, 0xffffffff)
                    lib.diag_pterm_owner(0xffffffff - seq)
                else:
                    lib.diag_drive_call(0x043f, 0xffffffff)
            cursor = 0
            while cursor < 160:
                wire = f'{{"diag":2,"after":{cursor}}}\n'.encode()
                buf = ct.create_string_buffer(640)
                size = lib.diag_line(wire, len(wire), 0, 1, buf)
                self.assertGreater(size, 0)
                self.assertLess(size, len(buf))
                page = json.loads(buf.raw[:size])
                self.assertEqual(page["lost"], 32 if cursor == 0 else 0)
                first = cursor + page["lost"]
                owners = [[index, 0xffffffff - first - index] for index, call in enumerate(page["calls"])
                          if call[1] == 0x044c]
                self.assertEqual(page["pterm_owners"], owners)
                self.assertGreater(page["through"], cursor)
                cursor = page["through"]

    def test_history_and_mailboxes(self):
        with tempfile.TemporaryDirectory() as temp:
            lib = self.library(temp)
            def query(record):
                buf = ct.create_string_buffer(640)
                size = lib.diag_line(record, len(record), 303, 1, buf)
                return json.loads(buf.raw[:size]) if size else None

            for i in range(300):
                lib.diag_drive_call(1024 + i, i)
            lib.diag_open(0, 301, 0)
            lib.diag_open(0, 302, 1)
            lib.diag_store(0, b"0123456789abcdef", 1)
            lib.diag_store(0, b"1123456789abcdef", -1)
            lib.diag_store(0, b"1123456789abcdef", 0)
            status = query(b'{"diag":1}\n')
            self.assertEqual(status["gem"], dict(id="0123456789abcdef", stored=1, locked=1,
                             errors=1, pending=0, polls=dict(opens=2, while_pending=1, last_ms=302)))
            self.assertEqual(status["drive_seq"], 300)
            history = DriveHistory()
            cursor = history.request_after(status)
            calls = []
            while cursor is not None:
                record = query(f'{{"diag":2,"after":{cursor}}}\n'.encode())
                self.assertEqual(record["after"], cursor)
                self.assertEqual(record["lost"], 172 if cursor == 0 else 0)
                self.assertGreater(record["through"], cursor)
                calls.extend(record["calls"])
                cursor = history.request_after(record)
                self.assertIsNone(history.request_after(record))
            self.assertEqual(calls, [[i, 1024 + i] for i in range(172, 300)])
            self.assertEqual(query(b'{"diag":2,"after":300}\n')["calls"], [])
            self.assertIsNone(query(b'{"diag":2,"after":18446744073709551616}\n'))
            self.assertIsNone(query(b'{"diag":2,"after":-1}\n'))
