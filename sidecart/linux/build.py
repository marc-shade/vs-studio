"""Build the gemlog3 Linux firmware plugin with the upstream Drives EmuMD port."""
import argparse
from array import array
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys

FILES = Path(__file__).resolve().parent
SIDECART = FILES.parent
UPSTREAM = "https://github.com/sidecartridge/md-drives-emulator.git"
# First upstream commit with the host firmware port and the flash settings tool.
PORT = "586dcdf6609cf9b49bf957bb640373914e1a747b"


def replace_once(path, old, new):
    text = path.read_text()
    if text.count(old) != 1:
        raise ValueError(f"unexpected upstream source in {path}")
    path.write_text(text.replace(old, new))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", default=UPSTREAM, help="Upstream repository URL or local clone")
    parser.add_argument("--guest", required=True, type=Path, help="gemlog3 68000 BOOT.BIN")
    parser.add_argument("--output", required=True, type=Path, help="New source and build directory")
    parser.add_argument("--watchdog", action="store_true", help="include the emulated runtime watchdog")
    parser.add_argument("--trace-protocol", action="store_true",
                        help="log host parser timeouts and checksum failures to Hatari stderr")
    args = parser.parse_args()
    guest = args.guest.resolve()
    raw = guest.read_bytes()
    if raw[:4] != bytes.fromhex("abcdef42") or len(raw) % 2:
        parser.error("--guest must be a big-endian Atari cartridge image")
    out = args.output.resolve()
    out.mkdir(parents=True, exist_ok=False)

    def run(*cmd):
        subprocess.run(cmd, cwd=out, check=True)

    run("git", "clone", "--quiet", "--no-checkout", args.source, ".")
    run("git", "checkout", "--quiet", "--detach", PORT)
    run("git", "submodule", "update", "--init", "emu/emumd")
    run("git", "apply", SIDECART / "drives-v1.2.0.patch")
    if args.trace_protocol:
        run("git", "apply", FILES / "protocol-trace.patch")
    for name in ("wire.h", "wifi_dispatch.h", "diagnostics.h", "diagnostics.c", "bridge.h",
                 "bridge.c", "gem_bridge.h", "gem_bridge.c", "pico_control.h", "pico_control.c"):
        shutil.copyfile(SIDECART / name, out / "rp/src" / name)
    if args.watchdog:
        run("git", "apply", SIDECART / "watchdog-drives.patch")
        for name in ("runtime_health.c", "runtime_health.h"):
            shutil.copyfile(SIDECART / name, out / "rp/src" / name)
        replace_once(out / "mdfw.ini", "_DEBUG=0", "_DEBUG=0\n    VS_RUNTIME_WATCHDOG=1\n    VS_EMUMD_WATCHDOG=1")
    shutil.copyfile(FILES / "cdc_pty.c", out / "emu/cdc_pty.c")
    shutil.copyfile(FILES / "tusb.h", out / "emu/shim/tusb.h")
    # glibc already declares ulong, with the host width. Firmware uses 32 bits.
    replace_once(out / "emu/prefix.h", "typedef uint32_t ulong;", "#define ulong uint32_t")
    # dl_iterate_phdr needs GNU declarations before the forced-includes run.
    replace_once(out / "mdfw.ini", "cflags = -O2 ", "cflags = -O2 -D_GNU_SOURCE ")
    run(sys.executable, "target/atarist/firmware.py", "--input", guest,
        "--output", "rp/src/include/target_firmware.h", "--array_name", "target_firmware")
    run("tools/dev/mdfw.sh", "build")
    plugin = out / "build/drives-emulator.mdfw"
    # The plugin stores a host-endian uint16_t array. Compare the entire
    # supplied guest, including its cartridge headers, before recording a build.
    words = array("H")
    words.frombytes(raw)
    if sys.byteorder == "little":
        words.byteswap()
    binary = plugin.read_bytes()
    if binary.count(words.tobytes()) != 1:
        raise ValueError("the plugin does not contain the complete supplied Atari image exactly once")
    record = dict(port=PORT, watchdog=args.watchdog, protocol_trace=args.trace_protocol, guest_bytes=len(raw), guest_sha256=hashlib.sha256(raw).hexdigest(),
                  plugin_sha256=hashlib.sha256(binary).hexdigest())
    (plugin.parent / "guest.json").write_text(json.dumps(record, indent=2) + "\n")
    print(f"PASS all {len(raw)} guest bytes matched the built firmware plugin")
    print(record["plugin_sha256"], plugin)


if __name__ == "__main__":
    main()
