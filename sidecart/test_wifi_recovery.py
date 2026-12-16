"""Check silent links and late clients with real local TLS and FIFO endpoints."""
from contextlib import closing
import json
import os
from pathlib import Path
import secrets
import select
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

from . import relay
from .debug_log import DebugLog
from .ports import client
from .test_wifi import peer, server_context
from .wifi import wifi_connection


def status_line():
    return json.dumps({"v": 1, "id": secrets.token_hex(8), "op": "S"},
                      separators=(",", ":")).encode("ascii") + b"\n"


@unittest.skipUnless(getattr(ssl, "HAS_PSK", False), "requires OpenSSL PSK")
class RecoveryTests(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.link = self.root / "link"
        self.journal = self.root / "debug.jsonl"
        self.key = secrets.token_bytes(32)
        self.context = server_context(self.key)

    def events(self):
        return [json.loads(line)["event"] for line in self.journal.read_text().splitlines()]

    def wait_link(self, proc=None):
        until = time.monotonic() + 3
        while not (self.link / "output").is_fifo():
            if proc is not None:
                self.assertIsNone(proc.poll())
            self.assertLess(time.monotonic(), until)
            time.sleep(.01)

    def test_silent_link_retires_client_and_does_not_replay(self):
        # Accept TCP data without sending any application response. No FIN
        # or ICMP error will tell the relay that its first peer is stuck.
        listener = self.enterContext(socket.create_server(("127.0.0.1", 0)))
        listener.settimeout(6)
        host, port = listener.getsockname()
        with subprocess.Popen(
                [sys.executable, "-B", relay.__file__, "--wifi", f"{host}:{port}",
                 "--directory", self.link, "--debug-log", self.journal],
                env=dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()),
                stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                sock, _ = listener.accept()
                sock.settimeout(6)
                with self.context.wrap_socket(sock, server_side=True) as old:
                    self.wait_link(proc)
                    with client(self.link) as (tx, rx):
                        previous = self.link.stat().st_ino
                        line = status_line()
                        os.write(tx, line)
                        self.assertEqual(old.recv(1024), line)
                        self.assertEqual(old.recv(1024), relay.SUMMARY)
                        # A retry cannot extend the outstanding probe deadline.
                        os.write(tx, line)
                        self.assertEqual(old.recv(1024), line)
                        self.assertTrue(select.select([rx], [], [], 7)[0])
                        self.assertEqual(os.read(rx, 512), b"")
                        sock, _ = listener.accept()
                        sock.settimeout(4)
                        with self.context.wrap_socket(sock, server_side=True) as new:
                            self.wait_link(proc)
                            self.assertNotEqual(previous, self.link.stat().st_ino)
                            with self.assertRaises(BrokenPipeError):
                                os.write(tx, line)
                            with client(self.link) as (fresh, _):
                                request = status_line()
                                self.assertNotEqual(line, request)
                                os.write(fresh, request)
                                self.assertEqual(new.recv(1024), request)
                stdout, stderr = proc.communicate(timeout=4)
                self.assertNotIn(self.key.hex().encode("ascii"), stdout + stderr)
                self.assertIn(b"disconnected", stderr)
            finally:
                if proc.poll() is None:
                    proc.terminate()
        self.assertFalse(self.link.exists())
        events = self.events()
        transitions = [e for e in events if e in
                       ("wifi_probe", "wifi_unresponsive", "wifi_lost", "wifi_retry", "wifi_reconnected")]
        self.assertEqual(transitions, ["wifi_probe", "wifi_unresponsive", "wifi_lost",
                                       "wifi_retry", "wifi_reconnected"])
        self.assertNotIn(self.key.hex(), self.journal.read_text())

    def test_slow_guest_with_responsive_pico_keeps_its_client(self):
        def upstream(sock):
            with self.context.wrap_socket(sock, server_side=True) as tls:
                self.wait_link()
                with client(self.link) as (tx, rx):
                    line = status_line()
                    os.write(tx, line)
                    self.assertEqual(tls.recv(1024), line)
                    self.assertEqual(tls.recv(1024), relay.SUMMARY)
                    tls.sendall(b'{"diag":1,"drive_seq":1}\n')
                    self.assertFalse(select.select([rx], [], [], .5)[0])
                    os.write(tx, line)
                    self.assertEqual(tls.recv(1024), line)

        with (patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()),
              peer(upstream) as endpoint, wifi_connection(endpoint) as tls,
              closing(DebugLog(self.journal)) as log,
              patch.object(relay, "WIFI_PROBE_AFTER", .1),
              patch.object(relay, "WIFI_PROBE_TIMEOUT", .25),
              self.assertRaisesRegex(ConnectionError, "cartridge disconnected")):
            relay.serve(tls, self.link, log, False, None)
        self.assertIn("wifi_probe", self.events())
        self.assertNotIn("wifi_unresponsive", self.events())

    def test_idle_silence_is_detected_without_a_client(self):
        def upstream(sock):
            with self.context.wrap_socket(sock, server_side=True) as tls:
                self.assertEqual(tls.recv(1024), relay.SUMMARY)
                # Repeated keepalives must not reset the first deadline.
                with tls.makefile("rb") as stream:
                    self.assertEqual(stream.readline(), relay.SUMMARY)
                    self.assertLess(len(stream.read(512)), 512)

        with (patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()),
              peer(upstream) as endpoint, wifi_connection(endpoint) as tls,
              closing(DebugLog(self.journal)) as log,
              patch.object(relay, "WIFI_KEEPALIVE", .08),
              patch.object(relay, "WIFI_PROBE_TIMEOUT", .25),
              self.assertRaisesRegex(TimeoutError, "Wi-Fi status probe")):
            relay.serve(tls, self.link, log, False, None)
        self.assertIn("wifi_unresponsive", self.events())
        self.assertFalse(self.link.exists())
