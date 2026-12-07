"""Real TLS loopback tests. Each test uses a fresh key held in memory."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import unittest
from unittest.mock import patch

from .control import transact
from .gem_control import Desktop
from .wifi import address, client_context, wifi_connection


HERE = Path(__file__).resolve().parent


def server_context(key):
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    ctx.set_ciphers("PSK-AES128-GCM-SHA256")
    ctx.set_psk_server_callback(lambda identity: key if identity == "vs-studio" else b"")
    return ctx


@contextmanager
def peer(handler):
    """Run a bounded peer for one connection and propagate server-side failures."""
    with socket.create_server(("127.0.0.1", 0)) as listener:
        listener.settimeout(3)

        def serve():
            sock, _ = listener.accept()
            with sock:
                sock.settimeout(3)
                handler(sock)

        with ThreadPoolExecutor(max_workers=1) as pool:
            worker = pool.submit(serve)
            try:
                yield listener.getsockname()
            finally:
                worker.result(timeout=6)


@unittest.skipUnless(getattr(ssl, "HAS_PSK", False), "requires OpenSSL PSK and Python 3.13+")
class WifiTest(unittest.TestCase):
    def setUp(self):
        self.key = secrets.token_bytes(32)
        self.enterContext(patch.dict(os.environ, VS_STUDIO_WIFI_PSK=self.key.hex()))

    def test_addresses_and_key_format(self):
        self.assertEqual(address("pico.local"), ("pico.local", 41680))
        self.assertEqual(address("[::1]:443"), ("::1", 443))
        for value in ("", ":123", "pico:", "pico:0", "pico:65536", "pico:tls", "https://pico"):
            with self.subTest(value=value), self.assertRaises(argparse.ArgumentTypeError):
                address(value)
        for value in ("", "0"*62, "g"*64, self.key.hex()+"\n"):
            with patch.dict(os.environ, VS_STUDIO_WIFI_PSK=value), self.assertRaises(ValueError):
                client_context()
        del os.environ["VS_STUDIO_WIFI_PSK"]
        with self.assertRaises(ValueError):
            client_context()

    def test_studio_cli_retries_identical_line_and_reads_fragmented_reply(self):
        ctx = server_context(self.key)

        def serve(sock):
            with ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                self.assertEqual((tls.version(), tls.cipher()[0]), ("TLSv1.2", "PSK-AES128-GCM-SHA256"))
                request = reader.readline(81)
                self.assertRegex(request, rb'^\{"v":1,"id":"[0-9a-f]{16}","op":"K","args":\[43\]\}\n\Z')
                self.assertEqual(reader.readline(81), request)
                reply = dict(v=1, id=json.loads(request)["id"], result="busy", page=0,
                             desk=0, strip=1, bank=1, track=1, pending=1)
                data = (json.dumps(reply)+"\n").encode()
                tls.sendall(b'{}\n{"v":1,"id":"old"}\n' + data[:16])
                tls.sendall(data[16:])

        with peer(serve) as (host, port):
            proc = subprocess.run([sys.executable, HERE/"control.py", "--wifi", f"{host}:{port}",
                                   "key", "+"], capture_output=True, text=True, timeout=5)
            self.assertEqual(proc.returncode, 2, proc.stderr)
            result = json.loads(proc.stdout)
            self.assertEqual((result["page"], result["prompt"]), ("Tracks", "record"))

    def test_gem_retries_and_matches_part(self):
        ctx = server_context(self.key)
        token = secrets.token_hex(8)
        data = bytes(range(128))
        request = {"gem": token, "get": "keys", "part": 2}

        def serve(sock):
            with ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                wire = f'{{"gem":"{token}","get":"keys","part":2}}\n'.encode()
                self.assertEqual(reader.readline(513), wire)
                self.assertEqual(reader.readline(513), wire)
                for part in (1, 2):
                    reply = dict(gem=token, result="ok", part=part, hex=(data if part == 2 else b"").hex())
                    tls.sendall((json.dumps(reply)+"\n").encode())

        with peer(serve) as endpoint, wifi_connection(endpoint) as tls:
            self.assertEqual(Desktop(tls, None).exchange(request, part=2), data)

    def test_authentication_and_policy_fail_closed(self):
        for scenario in ("wrong key", "disallowed cipher", "TLS 1.3 only"):
            ctx = server_context(secrets.token_bytes(32) if scenario == "wrong key" else self.key)
            if scenario == "disallowed cipher":
                ctx.set_ciphers("PSK-AES256-GCM-SHA384")
            if scenario == "TLS 1.3 only":
                ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_3

            def serve(sock):
                with self.assertRaises(ssl.SSLError):
                    ctx.wrap_socket(sock, server_side=True)

            with self.subTest(scenario=scenario), peer(serve) as endpoint, self.assertRaises(ssl.SSLError):
                with wifi_connection(endpoint):
                    self.fail("incompatible or unauthenticated peer accepted")

    def test_bounded_reply_timeout_disconnect_and_oversize(self):
        ctx = server_context(self.key)
        for scenario, error in (("partial", TimeoutError), ("closed", ConnectionError), ("oversize", ValueError)):
            def serve(sock):
                with ctx.wrap_socket(sock, server_side=True) as tls, tls.makefile("rb") as reader:
                    request = reader.readline(81)
                    if scenario == "partial":
                        tls.sendall(b"{")
                        # The client must close when its request deadline expires.
                        self.assertEqual(reader.readline(81), b"")
                    elif scenario == "oversize":
                        token = json.loads(request)["id"]
                        tls.sendall(f'{{"v":1,"id":"{token}","padding":"'.encode() + b"x"*512 + b'"}\n')

            with self.subTest(scenario=scenario), peer(serve) as endpoint, wifi_connection(endpoint) as tls:
                with self.assertRaises(error):
                    transact(tls, "S", (), .2)

    def test_handshake_deadline(self):
        def serve(sock):
            self.assertTrue(sock.recv(4096))  # ClientHello
            self.assertEqual(sock.recv(4096), b"")

        with peer(serve) as endpoint, self.assertRaises(TimeoutError):
            with wifi_connection(endpoint, timeout=.2):
                self.fail("handshake completed without a TLS response")
