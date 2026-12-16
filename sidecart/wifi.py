"""Authenticated TLS 1.2 client for the cartridge command port."""
import argparse
from contextlib import contextmanager
import ipaddress
import os
from queue import Empty, Queue
import re
import socket
import ssl
from threading import Thread
import time


DEFAULT_PORT = 41680
CIPHER = "PSK-AES128-GCM-SHA256"
IDENTITY = "vs-studio"


def address(value):
    """Parse a hostname or IP, optionally followed by a port (bracket IPv6)."""
    match = re.fullmatch(r"(?:\[([^\]]+)\]|([^\s:/\[\]]+))(?::([0-9]{1,5}))?", value)
    if not match:
        raise argparse.ArgumentTypeError("expected HOST[:PORT] or [IPv6][:PORT]")
    ipv6, host, port = match.groups()
    if ipv6 is not None:
        try:
            host = str(ipaddress.IPv6Address(ipv6))
        except ValueError as exc:
            raise argparse.ArgumentTypeError("invalid IPv6 address") from exc
    number = int(port) if port else DEFAULT_PORT
    if not 1 <= number <= 65535:
        raise argparse.ArgumentTypeError("Wi-Fi port must be in 1..65535")
    return host, number


def client_context():
    encoded = os.environ.get("VS_STUDIO_WIFI_PSK", "")
    if not re.fullmatch(r"[0-9a-fA-F]{64}", encoded):
        raise ValueError("VS_STUDIO_WIFI_PSK must contain exactly 64 hex digits")
    if not getattr(ssl, "HAS_PSK", False):
        raise RuntimeError("--wifi requires Python 3.13+ with OpenSSL PSK support")
    key = bytes.fromhex(encoded)
    ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
    # The selected suite authenticates both peers with the PSK.
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.set_ciphers(CIPHER)
    ctx.set_psk_client_callback(lambda hint: (IDENTITY, key))
    return ctx


def remaining(deadline):
    seconds = deadline - time.monotonic()
    if seconds <= 0:
        raise TimeoutError("Wi-Fi connection timed out")
    return seconds


def resolve(endpoint, deadline):
    # getaddrinfo can block beyond the socket timeout, including on mDNS.
    result = Queue(maxsize=1)

    def lookup():
        try:
            result.put(socket.getaddrinfo(*endpoint, type=socket.SOCK_STREAM))
        except (OSError, UnicodeError) as exc:
            result.put(exc)

    Thread(target=lookup, daemon=True).start()
    try:
        addresses = result.get(timeout=remaining(deadline))
    except Empty:
        raise TimeoutError("Wi-Fi address lookup timed out") from None
    if isinstance(addresses, Exception):
        raise addresses
    return addresses


class WifiTarget:
    """Keep one operator configuration across a relay's fresh connections."""

    def __init__(self, endpoint):
        self.endpoint = endpoint
        self.context = client_context()


@contextmanager
def wifi_connection(endpoint, timeout=5):
    target = endpoint if isinstance(endpoint, WifiTarget) else WifiTarget(endpoint)
    deadline = time.monotonic() + timeout
    last_error = None
    for family, kind, proto, _, addr in resolve(target.endpoint, deadline):
        with socket.socket(family, kind, proto) as sock:
            sock.settimeout(remaining(deadline))
            try:
                sock.connect(addr)
            except OSError as exc:
                last_error = exc
                continue
            sock.settimeout(remaining(deadline))
            with target.context.wrap_socket(sock) as tls:
                yield tls
            return
    raise last_error or ConnectionError("Wi-Fi host has no stream address")
