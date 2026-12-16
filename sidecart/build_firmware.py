#!/usr/bin/env python3
"""Build a separate Pico W Drives Emulator app from v1.2.0. Writes only to a fresh output directory."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
UPSTREAM = "https://github.com/sidecartridge/md-drives-emulator.git"
BASE = "9b784712ef869f5a81ff8d803580270863926026"
APP = "0b249801-d810-4692-9716-26a669ba7e84"
VERSION = "v1.2.0-gemlog5"
WIFI_APP = "30fad033-5d02-46dc-afbb-ea80b1a42d6b"
WIFI_VERSION = "v1.2.0-gemwifi4"
SIGNAL_APP = "41968e4f-cfd6-4f3c-8388-738bbe79142a"
SIGNAL_VERSION = "v1.2.0-signal6"
ACIA_APP = "706e7398-d39f-432a-83a8-a4b7568c64f5"
ACIA_VERSION = "v1.2.0-acia1"
TOS100_APP = "c2ad6dab-29f2-4df4-b13e-486bf8666ff2"
TOS100_VERSION = "v1.2.0-tos100a"
TRAP_APP = "324e10c8-c38c-4a41-84db-3ccf9bc50f3e"
TRAP_VERSION = "v1.2.0-trap1"
RECOVERY_APP = "ff83fc86-ab61-4486-95cd-995a5c341ad9"
RECOVERY_VERSION = "v1.2.0-recover1"
BANK_APP = "ff3cc5f2-2a32-4722-9c1e-01e74b5286be"
BANK_VERSION = "v1.2.0-bank1"
IDLE_APP = "16c1319d-e791-4529-a6f2-5cef3495c74f"
IDLE_VERSION = "v1.2.0-idle1"
ARGS_APP = "1866cd65-c0d1-410d-b29a-28d714a2b7f2"
ARGS_VERSION = "v1.2.0-args1"
WORD_APP = "07432174-4ee6-4969-bdf6-56246c9f23cb"
WORD_VERSION = "v1.2.0-word1"


def word_status_reads(body):
    """Change the two stack-selection reads without pushing on the caller's stack."""
    # Memory BTST reads a byte on the 68000. Use the same exception word
    # in D0 instead. At entry, the next opcode load replaces D0.w. At the
    # second check A1 holds the full handler address originally in D0.
    edits = (
        ("exec_trapped_handler:\n    btst #5, (sp)",
         "exec_trapped_handler:\n    move.w (sp),d0\n    btst #13,d0"),
        ("    btst #5, (a0)\n    bne.s .gd_args",
         "    move.w (a0),d0\n    btst #13,d0\n    bne.s .gd_args"),
        (".gd_go:\n\tjmp (a1)", ".gd_go:\n    move.l a1,d0\n\tjmp (a1)"),
    )
    for old, new in edits:
        if body.count(old) != 1:
            raise ValueError("unknown GEMDRIVE status check or handler entry")
        body = body.replace(old, new)
    return body


def pack_recovery(guest, bank_screen, idle_guard=False, open_args=False, word_status=False):
    """Keep the fixed $fa1000 driver entry and $fa2a00 floppy boundary."""
    source = guest / "src/gemdrive.s"
    linker = guest / "src/gemdrive.ld"
    layout = linker.read_text()
    code = source.read_text()
    anchors = ("    org $FA1000 ", "gemdrive_start:\n", "    bsr save_vectors\n",
               "; AES requests SSP", "gemdrive_end:\n")
    if (layout.count("0x001000") != 2 or any(code.count(a) != 1 for a in anchors)
            or [code.index(a) for a in anchors] != sorted(code.index(a) for a in anchors)):
        raise ValueError("unsupported GEMDRIVE layout")
    # The AES helper is assembled once, from the same patch as --tos100.
    # Both it and the optional screen helper run directly in cartridge ROM.
    org, start, install, extension, end = (code.index(a) for a in anchors)
    helpers = code[extension:end]
    startup = ""
    if bank_screen:
        helpers += (HERE / "bank_screen.s").read_text() + "\n"
        startup = "    bsr gd_bank_screen\n"
    body = code[install:extension]
    if idle_guard:
        helpers += (HERE / "idle_guard.s").read_text() + "\n"
        # Do not intercept the loader's internal Fopen during Pexec.
        left, right = body.index("\n.Fopen:\n"), body.index("\n.Fclose:\n")
        send = "    send_write_sync CMD_FOPEN_CALL, 256\n"
        if body[left:right].count(send) != 1:
            raise ValueError("unknown Fopen handler")
        body = (body[:left] + body[left:right].replace(send, "    bsr gd_guard_open\n")
                + body[right:])
        if open_args:
            helpers += (HERE / "open_args.s").read_text() + "\n"
            first = "\n.Fopen:\n    move.l 8(a0),a4"
            if body.count(first) != 1:
                raise ValueError("unknown Fopen argument selection")
            body = body.replace(first, "\n.Fopen:\n    bsr gd_open_args\n"
                                "    bne .gd_return\n    move.l 8(a0),a4")
    if word_status:
        if not open_args or not idle_guard:
            raise ValueError("word reads require both Fopen guards")
        body = word_status_reads(body)
    source.write_text(code[:org] + "    org $FA0C00\n" + helpers
                      + "    dcb.b $FA1000-*,0\n" + code[start:install] + startup
                      + body + code[end:])
    linker.write_text(layout.replace("0x001000", "0x000C00"))


def check_recovery_image(guest):
    image = (guest / "build/BOOT.BIN").read_bytes()
    if (image[0x1000:0x1006] != bytes.fromhex("4ab9 00fa 825c")
            or image[0xc00:0xc08] != bytes.fromhex("0cb8 00fc 0000 04f2")
            or any(image[0x0ff0:0x1000]) or any(image[0x29f0:0x2a00])):
        raise ValueError("missing recovery code or driver section out of room")


def run(*args, **kw):
    return subprocess.run(args, check=True, **kw)


def check_uf2(image, raw):
    blocks = len(image) // 512
    if len(image) % 512 or blocks != (len(raw)+255)//256:
        raise ValueError("incorrect UF2 block count")
    payload = bytearray()
    for i in range(blocks):
        block = image[i*512:(i+1)*512]
        fields = struct.unpack_from("<8I", block)
        if fields != (0x0a324655, 0x9e5d5157, 0x2000, 0x10000000+256*i,
                      256, i, blocks, 0xe48bff56) or block[-4:] != bytes.fromhex("30 6f b1 0a"):
            raise ValueError(f"invalid RP2040 UF2 record {i}")
        payload.extend(block[32:288])
    if payload[:len(raw)] != raw or len(payload)>1024*1024:
        raise ValueError("UF2 differs from linked image or exceeds application flash")


def check_wifi_tls(work, mbedtls):
    import secrets
    import socket
    import ssl

    host = work/"host"
    run("cmake", "-S", mbedtls, "-B", host, "-DENABLE_TESTING=OFF", "-DENABLE_PROGRAMS=OFF",
        "-DCMAKE_BUILD_TYPE=Release", "-DMBEDTLS_CONFIG_FILE="+str(HERE/"wifi_mbedtls_config.h"))
    run("cmake", "--build", host, "--parallel", "6")
    run("cc", "-O2", "-Dmain=bench_main", "-c", HERE/"bench_bridge.c", "-o", host/"bench.o")
    exe = host/"wifi_tls_gate"
    run("cc", "-O2", "-Wall", "-Werror", "-I"+str(HERE), "-I"+str(mbedtls/"include"),
        '-DMBEDTLS_CONFIG_FILE="wifi_mbedtls_config.h"', HERE/"wifi_tls_gate.c", HERE/"wifi_tls.c",
        HERE/"diagnostics.c", HERE/"bridge.c", HERE/"gem_bridge.c", host/"bench.o",
        host/"library/libmbedtls.a", host/"library/libmbedx509.a", host/"library/libmbedcrypto.a",
        "-Wl,--wrap=mbedtls_memory_buffer_alloc_init", "-o", exe)
    key = secrets.token_bytes(32)

    def exchange(capacity, identity="vs-studio", client_key=key):
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        ctx.minimum_version = ctx.maximum_version = ssl.TLSVersion.TLSv1_2
        ctx.check_hostname = False
        ctx.verify_mode = ssl.CERT_NONE
        ctx.set_ciphers("PSK-AES128-GCM-SHA256")
        ctx.set_psk_client_callback(lambda hint: (identity, client_key))
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            client = socket.create_connection(listener.getsockname(), timeout=5)
            accepted, _ = listener.accept()
        with client, accepted, subprocess.Popen([exe, str(accepted.fileno()), str(capacity)],
                cwd=host, pass_fds=(accepted.fileno(),), stdin=subprocess.PIPE, stdout=subprocess.PIPE) as server:
            accepted.close()
            server.stdin.write(key)
            server.stdin.close()
            negotiated = answered = False
            try:
                with ctx.wrap_socket(client) as tls:
                    negotiated = True
                    if tls.version() != "TLSv1.2" or tls.cipher()[0] != "PSK-AES128-GCM-SHA256":
                        raise ValueError("unexpected protocol negotiated")
                    tls.sendall(b'{"diag":1}\n')
                    with tls.makefile("rb") as lines:
                        reply = json.loads(lines.readline(641))
                    if reply.get("source") != "pico" or reply.get("diag") != 1:
                        raise ValueError("firmware dispatcher did not answer the diagnostic request")
                    answered = True
            except (ssl.SSLError, ConnectionResetError, BrokenPipeError):
                # The unmodified server aborts on a failed handshake or on arena exhaustion.
                answered = False
            status = server.wait(timeout=5)
            if status not in (0, 2):
                raise ValueError(f"host BIO failed with exit {status}")
            return negotiated, answered, int(server.stdout.read())

    _, ok, arena = exchange(0)
    if not ok:
        raise ValueError("firmware TLS handshake failed at its configured arena size")
    if exchange(0, identity="unknown")[0] or exchange(0, client_key=secrets.token_bytes(32))[0]:
        raise ValueError("firmware accepted an invalid identity or PSK")
    # Probe the actual allocator including its metadata and fragmentation. All
    # probes use a new process and the exact same compiled mbedTLS configuration.
    low, high = 1, arena
    while low < high:
        limit = (low + high) // 2
        if exchange(limit)[1]:
            high = limit
        else:
            low = limit + 1
    if not exchange(high)[1] or (high > 1 and exchange(high-1)[1]):
        raise ValueError("TLS arena boundary did not reproduce")
    print(f"TLS loopback passed, wrong key and identity rejected, {struct.calcsize('P')*8}-bit host "
          f"handshake and diagnostic reply fit {high}/{arena} arena bytes, {arena-high} bytes headroom")


def main():
    ap=argparse.ArgumentParser(description=__doc__, epilog=(
        "Provision /VSNET.KEY offline. For Booster or File Manager, use a keyless card "
        "or first remove the key from the existing card in a trusted reader. "
        "Power off before changing cards. See sidecart/README.md for single-card setup."))
    ap.add_argument("--watchdog", action="store_true", help="build the separate watchdog-enabled test image")
    ap.add_argument("--wifi", action="store_true", help="build the separate TLS-PSK + USB application")
    ap.add_argument("--signal", action="store_true", help="enable a manual USB radio reading in a separate Wi-Fi watchdog image")
    ap.add_argument("--acia", action="store_true", help="build a separate TOS 1.00 ACIA startup comparison image")
    ap.add_argument("--tos100", action="store_true",
                    help="build a separate TOS 1.00 comparison with ACIA recovery, AES startup stack and Pexec ownership")
    ap.add_argument("--trap-check", action="store_true",
                    help="compare Signal 6 with a checked GEMDOS termination dispatch")
    ap.add_argument("--bank-screen", action="store_true",
                    help="reserve lower-bank video RAM on a matching 1 MiB TOS 1.00 ST")
    ap.add_argument("--idle-guard", action="store_true",
                    help="check the saved user status across a desktop Fopen on the bank image")
    ap.add_argument("--open-args", action="store_true",
                    help="check Fopen argument selection before reading the pathname in the idle image")
    ap.add_argument("--word-status", action="store_true",
                    help="compare word reads of the stacked status on the Args image")
    ap.add_argument("--check-wifi-tls", action="store_true",
                    help="exercise the firmware TLS profile on Linux loopback and measure its arena headroom")
    ap.add_argument("--source", default=UPSTREAM, help="upstream Git URL or local Git checkout containing v1.2.0")
    ap.add_argument("--output",required=True,type=Path)
    ap.add_argument("--vasm",default="vasmm68k_mot")
    ap.add_argument("--vlink",default="vlink")
    args=ap.parse_args()
    if args.check_wifi_tls and not args.wifi:
        ap.error("--check-wifi-tls requires --wifi")
    if args.signal and not (args.wifi and args.watchdog):
        ap.error("--signal requires --wifi --watchdog")
    if args.acia and not args.signal:
        ap.error("--acia requires --signal")
    if args.tos100 and (not args.signal or args.acia):
        ap.error("--tos100 requires --signal and already includes the ACIA guard")
    if args.trap_check and (not args.signal or args.acia):
        ap.error("--trap-check requires --signal and supports the ACIA guard via --tos100")
    if args.bank_screen and not (args.tos100 and args.trap_check):
        ap.error("--bank-screen requires --tos100 and --trap-check")
    if args.idle_guard and not args.bank_screen:
        ap.error("--idle-guard requires --bank-screen")
    if args.open_args and not args.idle_guard:
        ap.error("--open-args requires --idle-guard")
    if args.word_status and not args.open_args:
        ap.error("--word-status requires --open-args")
    dest=args.output.resolve()
    if dest.exists():
        ap.error("output must be a new directory")
    app, version = (WIFI_APP, WIFI_VERSION) if args.wifi else (APP, VERSION)
    if args.watchdog:
        app = "2788be46-9d34-4003-9311-87c33c729759" if not args.wifi else "1dcc53b5-97a6-4018-a048-3339a2f865d7"
        version = "v1.2.0-gemwatch4" if not args.wifi else "v1.2.0-wifiwatch4"
    if args.signal:
        app, version = SIGNAL_APP, SIGNAL_VERSION
    if args.acia:
        app, version = ACIA_APP, ACIA_VERSION
    if args.tos100:
        app, version = TOS100_APP, TOS100_VERSION
    if args.trap_check:
        app, version = TRAP_APP, TRAP_VERSION
    if args.trap_check and args.tos100:
        app, version = RECOVERY_APP, RECOVERY_VERSION
    if args.bank_screen:
        app, version = BANK_APP, BANK_VERSION
    if args.idle_guard:
        app, version = IDLE_APP, IDLE_VERSION
    if args.open_args:
        app, version = ARGS_APP, ARGS_VERSION
    if args.word_status:
        app, version = WORD_APP, WORD_VERSION
    env=dict(os.environ,BOARD_TYPE="pico_w",DEBUG_MODE="0",RELEASE_VERSION=version,APP_UUID_KEY=app)
    with tempfile.TemporaryDirectory() as tmp:
        work=Path(tmp)
        src=work/"drives"
        run("git","clone","-q","--branch","v1.2.0","--depth","1",args.source,src)
        if subprocess.check_output(["git","-C",src,"rev-parse","HEAD"],text=True).strip()!=BASE:
            raise ValueError("upstream tag differs from pinned SHA")
        for name,variable in (("pico-sdk","PICO_SDK_PATH"),("pico-extras","PICO_EXTRAS_PATH"),
                              ("fatfs-sdk","FATFS_SDK_PATH")):
            if not env.get(variable):
                run("git","submodule","update","--init","--recursive",name,cwd=src)
                env[variable]=str(src/name)
            expected=subprocess.check_output(["git","rev-parse","HEAD:"+name],cwd=src)
            installed=subprocess.check_output(["git","rev-parse","HEAD"],cwd=env[variable])
            if expected!=installed:
                raise ValueError(f"{variable} is at a different dependency revision")
        run("git","apply",HERE/"drives-v1.2.0.patch",cwd=src)
        run("git","apply",HERE/"drives-rom3-idle.patch",cwd=src)
        run("git","apply",HERE/"drives-private-wait.patch",cwd=src)
        rp=src/"rp/src"
        for name in ("wire.h","input_history.h","wifi_dispatch.h","diagnostics.h","diagnostics.c","bridge.h","bridge.c","gem_bridge.h","gem_bridge.c","pico_control.h","pico_control.c"):
            shutil.copyfile(HERE/name,rp/name)
        if args.watchdog:
            run("git", "apply", HERE / "watchdog-drives.patch", cwd=src)
            for name in ("runtime_health.c", "runtime_health.h"):
                shutil.copyfile(HERE/name, rp/name)
            cmake = rp/"CMakeLists.txt"
            source = cmake.read_text()
            if source.count("    pico_control.c\n") != 1:
                raise ValueError("unexpected control source list")
            cmake.write_text(source.replace("set(RP_SOURCES", "add_compile_definitions(VS_RUNTIME_WATCHDOG=1)\nset(RP_SOURCES", 1)
                             .replace("    pico_control.c\n", "    pico_control.c runtime_health.c\n"))
        if args.wifi:
            env["PICO_MALLOC_PANIC"] = "0"
            sdk = Path(env["PICO_SDK_PATH"]).resolve()
            for lib in ("mbedtls", "lwip", "cyw43-driver"):
                expected = subprocess.check_output(["git", "rev-parse", "HEAD:lib/"+lib], cwd=sdk)
                installed = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=sdk/"lib"/lib)
                if expected != installed:
                    raise ValueError(f"{lib} differs from the pinned SDK submodule")
            env["PICO_LWIP_PATH"] = str(sdk/"lib/lwip")
            driver = work/"cyw43-driver"
            run("git", "clone", "-q", "--local", sdk/"lib/cyw43-driver", driver)
            run("git", "apply", HERE/"cyw43-wifi-poll.patch", cwd=driver)
            env["PICO_CYW43_DRIVER_PATH"] = str(driver)
            run("git", "apply", HERE/"drives-wifi-v1.2.0.patch", cwd=src)
            if args.signal:
                run("git", "apply", HERE/"drives-tos-snapshot.patch", cwd=src)
                run("git", "apply", HERE/"drives-absolute.patch", cwd=src)
                if args.acia or args.tos100:
                    run("git", "apply", HERE/"drives-acia.patch", cwd=src)
                if args.tos100:
                    run("git", "apply", HERE/"drives-resident.patch", cwd=src)
                    run("git", "apply", HERE/"drives-aes-stack.patch", cwd=src)
                if args.trap_check:
                    run("git", "apply", HERE/"drives-trap-check.patch", cwd=src)
                    with (rp/"CMakeLists.txt").open("a") as cmake:
                        cmake.write("\ntarget_compile_definitions(${PROJECT_NAME} PRIVATE VS_TRAP_CHECK=1)\n")
                        if args.idle_guard:
                            cmake.write("\ntarget_compile_definitions(${PROJECT_NAME} PRIVATE VS_IDLE_GUARD=1)\n")
                        if args.open_args:
                            cmake.write("\ntarget_compile_definitions(${PROJECT_NAME} PRIVATE VS_OPEN_ARGS=1)\n")
                with (rp/"CMakeLists.txt").open("a") as cmake:
                    cmake.write("\ntarget_compile_definitions(${PROJECT_NAME} PRIVATE VS_WIFI_SIGNAL=1)\n")
            for name in ("wifi_control.c", "wifi_control.h", "wifi_tls.c", "wifi_tls.h", "wifi_mbedtls_config.h"):
                shutil.copyfile(HERE/name, rp/name)
        guest=src/"target/atarist"
        if args.tos100 and args.trap_check:
            pack_recovery(guest, args.bank_screen, args.idle_guard, args.open_args, args.word_status)
        run("make","build",f"VASM={args.vasm}",f"VLINK={args.vlink}","DEBUG_MODE=0",
            "VERSION_MAJOR=1","VERSION_MINOR=2","VERSION_PATCH=0",cwd=guest)
        if args.tos100 and args.trap_check:
            check_recovery_image(guest)
        run("python3","firmware.py","--input","build/BOOT.BIN","--output",rp/"include/target_firmware.h",
            "--array_name","target_firmware",cwd=guest)
        build=work/"build"
        run("cmake","-S",rp,"-B",build,"-DCMAKE_BUILD_TYPE=Release",env=env)
        run("cmake","--build",build,"--parallel","6",env=env)
        image=(build/"rp.uf2").read_bytes()
        raw = (build/"rp.bin").read_bytes()
        check_uf2(image, raw)
        symbols = subprocess.check_output(["arm-none-eabi-nm", "--defined-only", build/"rp.elf"], text=True, env=env)
        addresses = {cols[2]: int(cols[0], 16) for row in symbols.splitlines()
                     if len(cols := row.split()) == 3}
        ram_end = addresses["__rom_in_ram_start__"]
        heap = addresses["__end__"]
        if addresses["__StackLimit"] != ram_end or heap > ram_end:
            raise ValueError("heap bounds do not respect the cartridge ROM window")
        print(f"Flash {len(raw)}/1048576 bytes, main RAM through BSS {heap-0x20000000}/{ram_end-0x20000000} bytes, "
              f"{ram_end-heap} bytes between heap start and cartridge ROM")
        if args.check_wifi_tls:
            check_wifi_tls(work, sdk/"lib/mbedtls")
        name=app+".uf2"
        manifest=json.loads((src/"desc/app.json").read_text())
        manifest.update(uuid=app,name="Drives + GEM Remote",version=version,binary=name,
                        md5=hashlib.md5(image).hexdigest(),description="Private Drives Emulator build with GEM desktop and VS Studio USB control.")
        if args.wifi:
            manifest.update(name="Drives + GEM Wi-Fi", description="GEM desktop and VS Studio control over USB or TLS-PSK on Wi-Fi.")
        if args.watchdog:
            manifest["name"] += " Watchdog"
        if args.signal:
            manifest.update(name="Drives + GEM Signal", description="USB and Wi-Fi control with the watchdog, TOS exit records and manual signal readings.")
        if args.acia:
            manifest.update(name="Drives + GEM ACIA", description="Signal 6 plus one guarded TOS 1.00 keyboard and MIDI interrupt check at startup.")
        if args.tos100:
            manifest.update(name="Drives + GEM TOS100",
                            description="TOS 1.00 startup and resident program comparison with USB and Wi-Fi diagnostics.")
        if args.trap_check:
            manifest.update(name="Drives + GEM Trap 1",
                            description="Signal 6 with GEMDOS exit frame verification and USB dispatch records.")
        if args.tos100 and args.trap_check:
            manifest.update(name="Drives + GEM Recovery",
                            description="TOS 1.00 startup, checked wait code and GEMDOS exit records.")
        if args.bank_screen:
            manifest.update(name="Drives + GEM Bank 1",
                            description="Recovery with a lower bank display test on matching 1 MiB TOS 1.00 systems.")
        if args.idle_guard:
            manifest.update(name="Drives + GEM Idle 1",
                            description="Bank 1 with a checked user status word on Fopen and USB correction records.")
        if args.open_args:
            manifest.update(name="Drives + GEM Args 1",
                            description="Idle 1 with an independent Fopen stack selection check before reading the filename.")
        if args.word_status:
            manifest.update(name="Drives + GEM Word 1",
                            description="Args 1 with two word reads for GEMDOS stack selection on TOS 1.00.")
        dest.mkdir(parents=True)
        if args.watchdog:
            symbols_dir = dest / "symbols"
            symbols_dir.mkdir()
            for filename in ("rp.elf", "rp.elf.map", "rp.bin"):
                shutil.copyfile(build / filename, symbols_dir / filename)
            shutil.copyfile(guest / "build/BOOT.BIN", symbols_dir / "BOOT.BIN")
        (dest/name).write_bytes(image)
        (dest/(app+".json")).write_text(json.dumps(manifest,indent=2)+"\n")
        print(f"{len(image)} bytes, SHA-256 {hashlib.sha256(image).hexdigest()}")


if __name__=="__main__":
    main()
