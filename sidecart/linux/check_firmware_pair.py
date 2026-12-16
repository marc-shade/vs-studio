"""Check the linked Pico program, UF2 and the actual guest inside the Linux plugin."""
import argparse
from hashlib import md5, sha256
import json
from pathlib import Path
import subprocess
import tempfile
from uuid import UUID

from ..build_firmware import check_uf2


def check(arm, firmware, objcopy):
    manifest, = arm.glob("*.json")
    app = json.loads(manifest.read_text())
    name = str(UUID(app["uuid"]))
    if manifest.stem != name or app["binary"] != name+".uf2":
        raise ValueError("unexpected app filename")
    uf2 = (arm / app["binary"]).read_bytes()
    if md5(uf2, usedforsecurity=False).hexdigest() != app["md5"]:
        raise ValueError("Booster manifest and UF2 disagree")
    elf = arm/"symbols/rp.elf"
    raw = (arm/"symbols/rp.bin").read_bytes()
    if not raw or not uf2:
        raise ValueError("empty Pico image")
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp)/"program.bin"
        subprocess.run([objcopy, "-O", "binary", elf, out], check=True)
        if out.read_bytes() != raw:
            raise ValueError("linked ELF differs from binary")
    check_uf2(uf2, raw)

    guest = (arm/"symbols/BOOT.BIN").read_bytes()
    build = firmware/"build"
    meta = json.loads((build/"guest.json").read_text())
    plugin = (build/"drives-emulator.mdfw").read_bytes()
    if (not guest or len(guest) % 2 or len(guest) != meta["guest_bytes"]
            or sha256(guest).hexdigest() != meta["guest_sha256"]
            or sha256(plugin).hexdigest() != meta["plugin_sha256"]):
        raise ValueError("guest or emulator does not match the build record")
    # Both builds store each 68000 word as a little-endian halfword.
    swap = bytearray(len(guest))
    swap[::2], swap[1::2] = guest[1::2], guest[::2]
    if raw.count(swap) != 1 or plugin.count(swap) != 1:
        raise ValueError("expected exactly one complete copy in each target")
    print(f"PASS {app['name']} {app['version']}, {len(uf2)//512} UF2 blocks, "
          f"{len(raw)} linked bytes, {len(guest)} Atari bytes matched inside both targets")
    print("UF2 SHA-256", sha256(uf2).hexdigest())
    print("Guest SHA-256", meta["guest_sha256"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arm", type=Path, required=True)
    parser.add_argument("--firmware", type=Path, required=True)
    parser.add_argument("--objcopy", default="arm-none-eabi-objcopy")
    check(**vars(parser.parse_args()))
