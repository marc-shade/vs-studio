#!/usr/bin/env bash
# Boot a private copy of the guarded diagnostic floppy on the bench TOS ROM.
set -euo pipefail
rom=$(realpath "${1:?usage: test_ramhold_owner.sh TOS_ROM GUARDED_IMAGE}")
image=$(realpath "${2:?missing guarded image}")
src=$(cd -- "$(dirname -- "$0")" && pwd)
sdk="$src/../atari-runtime"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
m68k-linux-gnu-gcc -m68000 -c "$src/ramhold_owner_test.S" -o parent.o
m68k-linux-gnu-ld --defsym=_base=0 -T "$sdk/stimage.ld" parent.o -o parent.elf
m68k-linux-gnu-objcopy -O binary parent.elf parent.bin
python3 "$sdk/mkprg.py" parent.elf parent.bin OWNER.PRG
cp "$image" test.st
mmove -i test.st ::AUTO/RAMHOLD.PRG ::RAMHOLD.TOS
mcopy -i test.st OWNER.PRG ::AUTO/OWNER.PRG
SDL_VIDEODRIVER=dummy SDL_AUDIODRIVER=dummy hatari --machine st --memsize 1 \
    --monitor rgb --tos "$rom" --patch-tos off --disk-a test.st --protect-floppy on \
    --sound off --confirm-quit off --benchmark --run-vbls 1810 \
    --trace gemdos --trace-file trace.log >hatari.log 2>&1
python3 - <<'PY'
from pathlib import Path
import re

trace = Path("trace.log").read_text()
pattern = (r'Pexec\(0, "\\AUTO\\OWNER\.PRG".*?Pexec\(3, "A:\\RAMHOLD\.TOS".*?'
           r'Pexec\(4, 0x0, (0x[0-9a-f]+), 0x0\).*?Ptermres\(.*?'
           r'Mfree\(\1\).*?Malloc\(0x8000\).*?Pterm\((\d+)\)')
result = re.search(pattern, trace, re.S | re.I)
if not result or result[2] != "0":
    raise SystemExit("FAIL: parent did not complete with a protected page after PE_GO and Mfree")
print("PASS: parent freed the child basepage and its next 32 KiB allocation began above $DFFF")
PY
