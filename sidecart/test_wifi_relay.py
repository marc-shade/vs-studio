"""Exercise the relay over a real loopback PSK session and private FIFOs."""
from contextlib import closing
import json
import os
from pathlib import Path
import secrets
import select
import ssl
import stat
import subprocess
import sys
import tempfile
from threading import Event
import time
import unittest
from unittest.mock import patch

from . import relay
from .debug_log import DebugLog
from .ports import client
from .test_wifi import peer, server_context
from .wifi import wifi_connection


def line(record):
    return json.dumps(record, separators=(",", ":")).encode() + b"\n"


@unittest.skipUnless(getattr(ssl, "HAS_PSK", False), "requires TLS-PSK support")
class WifiRelayTest(unittest.TestCase):
    def setUp(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.link = root / "link"
        self.journal = root / "remote.jsonl"
        self.key = secrets.token_bytes(32)
        self.ctx = server_context(self.key)

    def launch(self, endpoint, key):
        host, port = endpoint
        return subprocess.Popen([sys.executable, Path(relay.__file__), "--wifi", f"{host}:{port}",
                                 "--directory", self.link, "--debug-log", self.journal],
                                env=dict(os.environ, VS_STUDIO_WIFI_PSK=key.hex()),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def events(self):
        return [json.loads(record) for record in self.journal.read_text().splitlines()]

    def test_validation_and_buffered_tls_replies(self):
        token = secrets.token_hex(8)
        requests = [line(dict(v=1, id=token, op="B", args=[n])) for n in range(2)]
        replies = b"".join(line(dict(v=1, id=token, result="ok", block=n, hex=bytes(range(128)).hex()))
                           for n in range(2))
        self.assertGreater(len(replies), 512)
        finished = Event()

        def upstream(sock):
            with self.ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                for request in requests:
                    self.assertEqual(reader.readline(81), request)
                tls.sendall(replies)  # One TLS record, spanning two relay reads.
                self.assertTrue(finished.wait(4))

        with peer(upstream) as endpoint, self.launch(endpoint, self.key) as process:
            try:
                deadline = time.monotonic() + 3
                while not (self.link / "output").is_fifo():
                    self.assertIsNone(process.poll())
                    self.assertLess(time.monotonic(), deadline)
                    time.sleep(.01)
                for path, mode in ((self.link, 0o700), (self.link / "input", 0o600), (self.link / "output", 0o600)):
                    self.assertEqual(stat.S_IMODE(path.stat().st_mode), mode)
                with client(self.link) as (tx, rx):
                    payload = b'{"diag":1}\n' + b"x"*520 + b"\n" + b"".join(requests)
                    self.assertEqual(os.write(tx, payload), len(payload))
                    received = bytearray()
                    while len(received) < len(replies):
                        self.assertTrue(select.select([rx], [], [], 2)[0], "TLS reply stalled in OpenSSL")
                        received.extend(os.read(rx, 1024))
                    self.assertEqual(received, replies)
                finished.set()
                stdout, stderr = process.communicate(timeout=5)
            finally:
                finished.set()
                if process.poll() is None:
                    process.terminate()
            self.assertEqual(process.returncode, 1)
            self.assertIn(b"disconnected", stderr)
            self.assertFalse(self.link.exists())
            self.assertNotIn(self.key.hex().encode(), stdout + stderr + self.journal.read_bytes())
        events = self.events()
        self.assertEqual([e["oversized"] for e in events if e["event"] == "client_request_rejected"], [False, True])
        self.assertEqual([bytes.fromhex(e["hex"]) for e in events if e["event"] == "wifi_tx"], requests)
        self.assertEqual(events[-1]["event"], "closed")

    def test_poll_count_ignores_keepalive_reply_in_flight(self):
        request = line({"studio_polls": "1234567890abcdef"})
        def upstream(sock):
            with self.ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                self.assertEqual(reader.readline(80), b'{"diag":1}\n')
                with client(self.link) as (tx, rx):
                    os.write(tx, request)
                    self.assertEqual(reader.readline(80), b'{"diag":1}\n')
                    tls.sendall(line({"diag": 1, "studio": {"polls": {"opens": 10}}})
                                + line({"diag": 1, "studio": {"polls": {"opens": 11}}}))
                    self.assertTrue(select.select([rx], [], [], 2)[0])
                    self.assertEqual(json.loads(os.read(rx, 512)),
                                     {"studio_polls": "1234567890abcdef", "opens": 11})

        with patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()), peer(upstream) as endpoint:
            with wifi_connection(endpoint) as tls, closing(DebugLog(self.journal)) as log:
                with patch.object(relay, "WIFI_KEEPALIVE", .25), self.assertRaises(ConnectionError):
                    relay.serve(tls, self.link, log, False, None)

    def test_bad_key_creates_no_fifo(self):
        def upstream(sock):
            with self.assertRaises(ssl.SSLError):
                self.ctx.wrap_socket(sock, server_side=True)

        wrong_key = secrets.token_bytes(32)
        with peer(upstream) as endpoint, self.launch(endpoint, wrong_key) as process:
            stdout, stderr = process.communicate(timeout=5)
            self.assertEqual(process.returncode, 1)
            self.assertNotIn(wrong_key.hex().encode(), stdout + stderr)
            self.assertFalse(self.link.exists())
            self.assertFalse(self.journal.exists())

    def test_idle_keepalive_does_not_request_drive_history(self):
        def upstream(sock):
            with self.ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                self.assertEqual(reader.readline(80), b'{"diag":1}\n')
                tls.sendall(b'{"diag":1,"drive_seq":23}\n')
                self.assertEqual(reader.readline(80), b'{"diag":1}\n')

        with patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()), peer(upstream) as endpoint:
            with wifi_connection(endpoint) as tls, closing(DebugLog(self.journal)) as log:
                with patch.object(relay, "WIFI_KEEPALIVE", .1), self.assertRaises(ConnectionError):
                    relay.serve(tls, self.link, log, False, None)

    def test_short_write_logs_only_accepted_prefix_and_ends_session(self):
        def upstream(sock):
            with self.ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                self.assertEqual(reader.read(), b'{"di')

        with patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()), peer(upstream) as endpoint:
            with wifi_connection(endpoint) as tls, closing(DebugLog(self.journal)) as log:
                original_send = tls.send
                with patch.object(tls, "send", lambda data: original_send(data[:4])):
                    with self.assertRaisesRegex(OSError, r"short Wi-Fi write \(4/11\)"):
                        relay.serve(tls, self.link, log, True, None)
        self.assertEqual([bytes.fromhex(e["hex"]) for e in self.events() if e["event"] == "wifi_tx"], [b'{"di'])
        self.assertFalse(self.link.exists())
