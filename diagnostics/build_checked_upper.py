"""Build opt-in checked upper-memory copies for this 1 MiB 1040ST bench."""
import argparse
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

if __package__:
    from .build_loadcheck import layout
else:
    from build_loadcheck import layout


ACC_GAP = 0x74000
STUDIO_TARGET = 0xc0000
ACCESSORY = "ad2620967cee0b9d8b9f454e1973282dbeb4b74774e8a388e3c53bd7ce6127a4"
GEMVIEW = "f44cbd933ab5956f6f433eb32671743f3e5bfae2d19e803d1f26d6ae0d8fde9d"
STUDIO = "f8d14e64cb1dc3faed5b64be7cbc6e439a93865dcb482395ea2727b3a9b18be0"
HEADER = struct.Struct(">H6IH")


def table():
    words = []
    for i in range(256):
        v = i
        for _ in range(8):
            v = (v >> 1) ^ (0xedb88320 if v & 1 else 0)
        words.append(v)
    return struct.pack(">256I", *words)


def image(data, accessory, *, gemview=False):
    source = hashlib.sha256(data).hexdigest()
    if gemview and not accessory:
        raise ValueError("GEMVIEW is an accessory")
    expected = (GEMVIEW if gemview else ACCESSORY) if accessory else STUDIO
    if source != expected:
        raise ValueError("input does not match the recorded SHA-256 for this comparison")
    text, initialized, bss, offsets = layout(data)
    payload = bytearray(data[28:28+text+initialized])
    if not 0 < len(payload) <= 65536 or not 0 < bss <= 131072 or (len(payload) | bss) & 1:
        raise ValueError("image exceeds the checked loader counters")
    if accessory and offsets:
        raise ValueError("GEMCTL must be position independent")
    for at in offsets:
        value, = struct.unpack_from(">I", payload, at)
        if value > len(payload) + bss:
            raise ValueError("relocated address outside Studio")
        struct.pack_into(">I", payload, at, value + STUDIO_TARGET)
    symbols = dict(accessory=int(accessory), acc_gap=ACC_GAP, studio_target=STUDIO_TARGET,
                   text_bytes=text, body_bytes=len(payload), bss_bytes=bss, body_crc=zlib.crc32(payload))
    src = Path(__file__).with_name("checked_upper.S").resolve()
    with tempfile.TemporaryDirectory() as directory:
        work = Path(directory)
        (work / "crc-table.bin").write_bytes(table())
        options = [arg for k, v in symbols.items() for arg in ("--defsym", f"{k}={v}")]
        subprocess.run(["m68k-linux-gnu-as", "-m68000", *options, "-o", "start.o", src],
                       cwd=work, check=True)
        for name, base in (("lo", 0), ("hi", 0x74000)):
            subprocess.run(["m68k-linux-gnu-ld", f"-Ttext={base:#x}", "-o", name, "start.o"],
                           cwd=work, check=True)
            subprocess.run(["m68k-linux-gnu-objcopy", "-j", ".text", "-O", "binary", name, name + ".bin"],
                           cwd=work, check=True)
        prefix = (work / "lo.bin").read_bytes()
        if prefix != (work / "hi.bin").read_bytes() or not prefix.endswith(table()):
            raise ValueError("the checked entry is not position independent")
    # The AES loader reserves T+B+D exactly for a desk accessory. A normal
    # application owns its TPA up to p_hitpa until the Studio CRT shrinks it.
    reserved = ACC_GAP - len(prefix) + bss if accessory else 0
    if reserved < 0 or len(prefix) & 1:
        raise ValueError("invalid reservation")
    header = HEADER.pack(0x601a, len(prefix), len(payload), reserved, 0, 0, 0, 0)
    built = header + prefix + payload + bytes(4)
    if layout(built) != (len(prefix), len(payload), reserved, []):
        raise ValueError("invalid checked image")
    return built, dict(symbols, original=source, loader=len(prefix), reserved=reserved,
                       relocations=len(offsets), result=hashlib.sha256(built).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    kind = parser.add_mutually_exclusive_group()
    kind.add_argument("--accessory", action="store_true", help="build the original GEMCTL comparison")
    kind.add_argument("--gemview", action="store_true", help="build the TOS 1.00 window diagnostic")
    parser.add_argument("original", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    accessory = args.accessory or args.gemview
    if args.output.suffix.upper() != (".ACC" if accessory else ".PRG"):
        parser.error("choose the appropriate ACC or PRG extension")
    contents, meta = image(args.original.read_bytes(), accessory, gemview=args.gemview)
    with args.output.open("xb") as f:
        f.write(contents)
    if args.output.read_bytes() != contents:
        raise OSError("output read-back failed")
    print(json.dumps(meta, sort_keys=True))
