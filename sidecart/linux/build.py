"""Build the gemlog3 Linux firmware plugin with the upstream Drives EmuMD port."""
import argparse
from array import array
import hashlib
import json
from pathlib import Path
import shlex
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


def enable_wifi(out, sdk):
    # Use the firmware's network.c, raw lwIP callbacks and pinned TLS library.
    # EmuMD supplies the CYW43 station and forwards loopback TCP to lwIP.
    sdk = sdk.resolve()
    for repo, tree, child in ((out, PORT, sdk), (sdk, "HEAD", sdk/"lib/mbedtls"),
                              (sdk, "HEAD", sdk/"lib/lwip")):
        entry = "pico-sdk" if repo == out else "lib/" + child.name
        expected = subprocess.check_output(["git", "rev-parse", f"{tree}:{entry}"], cwd=repo)
        actual = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=child)
        if actual != expected:
            raise ValueError(f"{entry} differs from the pinned revision")

    subprocess.run(["git", "apply", SIDECART / "drives-wifi-v1.2.0.patch"], cwd=out, check=True)
    for name in ("wifi_control.c", "wifi_control.h", "wifi_tls.c", "wifi_tls.h", "wifi_mbedtls_config.h"):
        shutil.copyfile(SIDECART/name, out/"rp/src"/name)
    shutil.copyfile(FILES/"entropy.c", out/"emu/entropy.c")
    replace_once(out/"emu/standins.c", "/* The Wi-Fi: never started, never connected. */",
                 "#ifndef VS_CONTROL_WIFI")
    replace_once(out/"emu/standins.c", "/* The SELECT button.", "#endif\n\n/* The SELECT button.")
    # This pinned Hatari serializes multiple options with semicolons. Other
    # EmuMD hosts use newline separators, as specified by the plugin ABI.
    replace_once(out/"emu/emumd/runtime/runtime.c", r"const char *eol = strchr(p, '\n');",
                 r'const char *eol = strpbrk(p, ";\n");')
    config = out/"mdfw.ini"
    replace_once(config, "    rp/src/network.c\n", "")
    replace_once(config, "_DEBUG=0", '_DEBUG=0\n    VS_CONTROL_WIFI=1\n    MBEDTLS_CONFIG_FILE="wifi_mbedtls_config.h"')
    tls = sdk/"lib/mbedtls"
    lib = out/"build/mbedtls"
    subprocess.run(["cmake", "-S", tls, "-B", lib, "-DENABLE_TESTING=OFF", "-DENABLE_PROGRAMS=OFF",
                    "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_POSITION_INDEPENDENT_CODE=ON",
                    "-DCMAKE_C_FLAGS=-fshort-enums -funsigned-char -fvisibility=hidden",
                    "-DMBEDTLS_CONFIG_FILE="+str(out/"rp/src/wifi_mbedtls_config.h")], check=True)
    subprocess.run(["cmake", "--build", lib, "--parallel", "6"], check=True)
    replace_once(config, "    rp/src/include\n", f"    rp/src/include\n    {tls}/include\n")
    archives = [str(lib/"library"/name) for name in ("libmbedtls.a", "libmbedx509.a", "libmbedcrypto.a")]
    replace_once(config, "[wifi]", "ldflags = " + shlex.join(archives) + "\n\n[wifi]\nlwip = " + str(sdk/"lib/lwip"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", default=UPSTREAM, help="Upstream repository URL or local clone")
    parser.add_argument("--guest", required=True, type=Path, help="gemlog3 68000 BOOT.BIN")
    parser.add_argument("--output", required=True, type=Path, help="New source and build directory")
    parser.add_argument("--watchdog", action="store_true", help="include the emulated runtime watchdog")
    parser.add_argument("--wifi-sdk", type=Path, help="enable the production station and TLS service using this pinned Pico SDK")
    parser.add_argument("--signal", action="store_true", help="enable manual USB radio diagnostics in the Wi-Fi watchdog plugin")
    parser.add_argument("--trap-check", action="store_true", help="use the Trap 1 BOOT.BIN with GEMDOS frame records")
    parser.add_argument("--trace-protocol", action="store_true",
                        help="log host parser timeouts and checksum failures to Hatari stderr")
    args = parser.parse_args()
    if args.signal and not (args.wifi_sdk and args.watchdog):
        parser.error("--signal requires --wifi-sdk and --watchdog")
    if args.trap_check and not args.signal:
        parser.error("--trap-check requires --signal")
    guest = args.guest.resolve()
    raw = guest.read_bytes()
    if args.trap_check != (b"GRR1" in raw and b"GER1" in raw):
        parser.error("supply --trap-check exactly when the guest includes the exit frame check")
    open_args = b"GAR1" in raw
    if (open_args != (b"GAE1" in raw)
            or open_args and not (args.trap_check and b"GSR1" in raw)):
        parser.error("incomplete Fopen argument checks in guest")
    word_checks = [raw.count(bytes.fromhex(sig)) for sig in (
        "3017 0800 000d 6622 4e68 3010",
        "3010 0800 000d 6606 4e68 5d88 6008",
        "5448 2009 4ed1 2f39",
    )]
    if any(word_checks) and (word_checks != [1, 1, 1] or not open_args):
        parser.error("incomplete word status checks in guest")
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
    run("git", "apply", SIDECART / "drives-rom3-idle.patch")
    if args.trace_protocol:
        run("git", "apply", FILES / "protocol-trace.patch")
    for name in ("wire.h", "input_history.h", "wifi_dispatch.h", "diagnostics.h", "diagnostics.c", "bridge.h",
                 "bridge.c", "gem_bridge.h", "gem_bridge.c", "pico_control.h", "pico_control.c"):
        shutil.copyfile(SIDECART / name, out / "rp/src" / name)
    if args.watchdog:
        run("git", "apply", SIDECART / "watchdog-drives.patch")
        for name in ("runtime_health.c", "runtime_health.h"):
            shutil.copyfile(SIDECART / name, out / "rp/src" / name)
        replace_once(out / "mdfw.ini", "_DEBUG=0", "_DEBUG=0\n    VS_RUNTIME_WATCHDOG=1\n    VS_EMUMD_WATCHDOG=1")
    if args.wifi_sdk:
        enable_wifi(out, args.wifi_sdk)
    if args.signal:
        run("git", "apply", "--include=rp/src/gemdrive.c", SIDECART / "drives-tos-snapshot.patch")
        replace_once(out/"mdfw.ini", "    VS_CONTROL_WIFI=1\n", "    VS_CONTROL_WIFI=1\n    VS_WIFI_SIGNAL=1\n")
    if args.trap_check:
        run("git", "apply", "--include=rp/src/gemdrive.c", SIDECART / "drives-trap-check.patch")
        replace_once(out/"mdfw.ini", "    VS_WIFI_SIGNAL=1\n", "    VS_WIFI_SIGNAL=1\n    VS_TRAP_CHECK=1\n")
        if b"GSR1" in raw:
            replace_once(out/"mdfw.ini", "    VS_TRAP_CHECK=1\n", "    VS_TRAP_CHECK=1\n    VS_IDLE_GUARD=1\n")
        if open_args:
            replace_once(out/"mdfw.ini", "    VS_IDLE_GUARD=1\n", "    VS_IDLE_GUARD=1\n    VS_OPEN_ARGS=1\n")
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
    record = dict(port=PORT, wifi=bool(args.wifi_sdk), watchdog=args.watchdog, protocol_trace=args.trace_protocol, guest_bytes=len(raw), guest_sha256=hashlib.sha256(raw).hexdigest(),
                  plugin_sha256=hashlib.sha256(binary).hexdigest())
    if args.signal:
        record["signal"] = True
    if args.trap_check:
        record["trap_check"] = True
        record["idle_guard"] = b"GSR1" in raw
        if open_args:
            record["open_args"] = True
        if all(word_checks):
            record["word_status"] = True
    (plugin.parent / "guest.json").write_text(json.dumps(record, indent=2) + "\n")
    print(f"PASS all {len(raw)} guest bytes matched the built firmware plugin")
    print(record["plugin_sha256"], plugin)


if __name__ == "__main__":
    main()
