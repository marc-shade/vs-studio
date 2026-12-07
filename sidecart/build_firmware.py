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
VERSION = "v1.2.0-gemlog2"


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


def main():
    ap=argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--source", default=UPSTREAM, help="upstream Git URL or local Git checkout containing v1.2.0")
    ap.add_argument("--output",required=True,type=Path)
    ap.add_argument("--vasm",default="vasmm68k_mot")
    ap.add_argument("--vlink",default="vlink")
    args=ap.parse_args()
    dest=args.output.resolve()
    if dest.exists():
        ap.error("output must be a new directory")
    env=dict(os.environ,BOARD_TYPE="pico_w",DEBUG_MODE="0",RELEASE_VERSION=VERSION,APP_UUID_KEY=APP)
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
        rp=src/"rp/src"
        for name in ("wire.h","diagnostics.h","diagnostics.c","bridge.h","bridge.c","gem_bridge.h","gem_bridge.c","pico_control.h","pico_control.c"):
            shutil.copyfile(HERE/name,rp/name)
        guest=src/"target/atarist"
        run("make","build",f"VASM={args.vasm}",f"VLINK={args.vlink}","DEBUG_MODE=0",
            "VERSION_MAJOR=1","VERSION_MINOR=2","VERSION_PATCH=0",cwd=guest)
        run("python3","firmware.py","--input","build/BOOT.BIN","--output",rp/"include/target_firmware.h",
            "--array_name","target_firmware",cwd=guest)
        build=work/"build"
        run("cmake","-S",rp,"-B",build,"-DCMAKE_BUILD_TYPE=Release",env=env)
        run("cmake","--build",build,"--parallel","6",env=env)
        image=(build/"rp.uf2").read_bytes()
        check_uf2(image,(build/"rp.bin").read_bytes())
        name=APP+".uf2"
        manifest=json.loads((src/"desc/app.json").read_text())
        manifest.update(uuid=APP,name="Drives + GEM Remote",version=VERSION,binary=name,
                        md5=hashlib.md5(image).hexdigest(),description="Private Drives Emulator build with GEM desktop and VS Studio USB control.")
        dest.mkdir(parents=True)
        (dest/name).write_bytes(image)
        (dest/(APP+".json")).write_text(json.dumps(manifest,indent=2)+"\n")
        print(f"{len(image)} bytes, SHA-256 {hashlib.sha256(image).hexdigest()}")


if __name__=="__main__":
    main()
