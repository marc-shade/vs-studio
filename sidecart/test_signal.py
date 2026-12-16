"""Enforce the USB boundary with real CLI processes and loopback TLS."""
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import time
import unittest

from . import gem_control, relay
from .ports import client
from .test_wifi import server_context


class SignalTests(unittest.TestCase):
    def test_direct_wifi_rejected_before_dialing(self):
        with socket.create_server(("127.0.0.1", 0)) as listener:
            host, port = listener.getsockname()
            proc = subprocess.run([sys.executable, "-B", gem_control.__file__,
                                   "--wifi", f"{host}:{port}", "signal"],
                                  capture_output=True, timeout=3)
            self.assertEqual(proc.returncode, 2)
            self.assertIn(b"requires a USB link", proc.stderr)
            listener.setblocking(False)
            with self.assertRaises(BlockingIOError):
                listener.accept()

    @unittest.skipUnless(getattr(ssl, "HAS_PSK", False), "requires TLS-PSK")
    def test_wifi_relay_rejects_signal_locally_and_keeps_the_connection(self):
        root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        link, log = root / "link", root / "relay.jsonl"
        key = secrets.token_bytes(32)
        listener = self.enterContext(socket.create_server(("127.0.0.1", 0)))
        listener.settimeout(5)
        host, port = listener.getsockname()
        cmd = [sys.executable, "-B", relay.__file__, "--wifi", f"{host}:{port}",
               "--directory", link, "--debug-log", log]
        with subprocess.Popen(cmd, env=dict(os.environ, VS_STUDIO_WIFI_PSK=key.hex()),
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
            try:
                sock, _ = listener.accept()
                sock.settimeout(5)
                with server_context(key).wrap_socket(sock, server_side=True) as tls:
                    deadline = time.monotonic() + 3
                    while not (link / "output").is_fifo():
                        self.assertLess(time.monotonic(), deadline)
                        time.sleep(.01)
                    with client(link) as pair:
                        with self.assertRaisesRegex(ValueError, "Pico USB relay"):
                            gem_control.read_signal(pair)
                        # A short radio token must also stay off the wire.
                        os.write(pair[0], b'{"signal":"1234"}\n')
                        token = secrets.token_hex(8)
                        line = f'{{"v":1,"id":"{token}","op":"S"}}\n'.encode("ascii")
                        self.assertEqual(os.write(pair[0], line), len(line))
                        self.assertEqual(tls.recv(512), line)
                proc.communicate(timeout=5)
            finally:
                if proc.poll() is None:
                    proc.terminate()
        events = [json.loads(s) for s in log.read_text().splitlines()]
        self.assertEqual([e["event"] for e in events if e["event"] == "client_request_rejected"],
                         ["client_request_rejected"])
        self.assertEqual([bytes.fromhex(e["hex"]) for e in events if e["event"] == "wifi_tx"], [line])
        self.assertFalse(link.exists())
