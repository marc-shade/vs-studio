# Upper-memory comparison for the 1 MiB 1040ST

**VERIFIED in Hatari.** Moving GEM Remote into the upper half of RAM also moved the unchanged Studio application above the three addresses involved in a replay of the 16 December incident. The standard card and application remain the controls. This is a diagnostic option for one configuration. It reduces free memory for other applications.

## Evidence

**OBSERVATION on the Atari.** Studio reached Tracks and raised exception 3. The cartridge saved a 108-byte TOS record. The instruction word was $6445, saved PC $29644, and the attempted access was $29689. The physical card retained the last command and reply. The command was a status request for sequence 806204317. Its reply used the same session but sequence 13733401 and omitted details from the version line. The Pico did not accept that reply. Neither link should treat a mismatched reply as success.

**VERIFIED in private guests.** The file on the card reproduced all 63,128 relocated bytes at the emulator entry point. Changing $2445 at $29642 to $6445 reproduced the record except for a timer in D3. GEM still answered normally. A second comparison placed the exact accessory instructions at $17948 using two relative branches before the unmodified body. That address comes from a previous physical crash on the earlier accessory. The accessory address during this launch is inferred.

| Additional changes in guest RAM | Last sequence | Reply length | Bridge |
| --- | ---: | ---: | --- |
| None | 806204317 | 108 | Delivered |
| $18642, $D0AE to $90AE | 13733401 | 108 | Expired |
| $18242, $246E to $646E | 806204317 | 76 | Delivered, version incomplete |
| Both changes | 13733401 | 74 | Expired, identical to card |

The sequence change turns an add into a subtract. It changes the digit accumulator multiplier from ten to six. The other change branches over the version formatting code. Two characters from the preceding crash report remain in the output buffer. Each changed word differs in bit 14 and each address has offset $242 in its 1 KiB block. The local evidence gate `reply-lane-audit` exited 0. Z3 returned `unsat` on the negation of 21 checks of the captured values, branch destinations, bit masks and offsets. The RAM changes in Hatari were deliberate. They establish one sufficient explanation for the observations.

## Building the comparison

Start in the Studio repository with the exact working copies of the programs from C and a new output directory. The builder refuses unknown binaries. GNU m68k binutils must be available.

```sh
/usr/bin/python3 -B -m diagnostics.build_checked_upper --accessory "$C/GEMCTL.ACC" "$OUT/GEMHI.ACC"
/usr/bin/python3 -B -m diagnostics.build_checked_upper "$C/VSSTUDIO/VSTUDIO.PRG" "$OUT/GUARD.PRG"
"$UNICORN_PYTHON" -B -m diagnostics.check_upper_boundaries "$C" "$OUT"
```

Use one accessory at a time. For the smallest comparison, keep the Studio executable unchanged and run only the accessory as GEMCTL.ACC on a private copy of the boot drive. Save the current accessory outside that drive. Restore it and cold boot to reverse the comparison. Do not leave a second active copy in the root. The optional GUARD.PRG is a separate comparison of the Studio loader and must use the same resource folder.

The accessory declares an additional $74000 bytes in its TOS memory allocation. Its entry checks the basepage and destination, copies its position-independent image, clears its BSS and reads back the destination. A CRC mismatch, nonzero BSS or invalid layout disables remote input and registers a diagnostic entry under Desk. The separate Studio launcher applies its relocation table at build time for $C0000. It checks space before copying, accounts for the retained space in the basepage and refuses to jump on a mismatch.

## Reproduction gates

Use the test machine's own TOS ROM, a private EmuMD build of Signal 6 and a private copy of C. All commands below operate in isolated guests. The common options in the Bash array `guest` are `--hatari`, `--tos`, `--disk`, `--bench`, `--drive`, `--firmware`, `--seed`, `--reference` and `--studio-reference`. The bench directory is the Atari tools checkout. The reference images are the original root and application folder used by the network cycle test. Use the original C tree even when running the upper layout gate. Each work directory must be new.

```bash
set -e
/usr/bin/python3 -B -m sidecart.linux.check_studio_fetch "${guest[@]}" \
    --log "$FAULT_LOG" --padding 0x8800 --work "$RUN/entry"
for case in control sequence version both
do
    /usr/bin/python3 -B -m sidecart.linux.check_reply_frame "${guest[@]}" \
        --log "$FAULT_LOG" --trace "$SESSION_LOG" --card "$REPLY_FOLDER" \
        --case "$case" --work "$RUN/replay-$case"
done
for case in original checked bad-crc
do
    /usr/bin/python3 -B -m sidecart.linux.check_upper "${guest[@]}" \
        --trace "$SESSION_LOG" --normal "$RUN/replay-control" --incident "$RUN/replay-both" \
        --case "$case" --work "$RUN/upper-$case"
done
```

The fault log contains one retained TOS frame. The session log includes the matching launch, crash request, status request and expiration records. The reply folder contains the two raw card files CMD.TXT and ACK.TXT. Keep these private. No keys or ROMs belong in the test repository.

**VERIFIED.** Each of the eight guest commands exited 0 in the bench run. The original program started at $92076. The alternate program started at $C0000. Both images matched the independent relocations and had 22,544 zero BSS bytes at entry. Both kept the three modified words in unused storage and returned the full 108-byte reply after quitting. The bad CRC case returned to GEM without starting Studio. The boundary check passed 34 paths using the linked 68000 code. Two additional cold boots reached GEM with the disabled accessory reporting CRC or NO RAM.

## Gaps / not covered

This comparison cannot distinguish a DRAM failure from a bus, power, timing or other fault. The two accessory instructions were inferred from the reply. No CPU trace of their physical fetch is available. Lower memory remains in use by TOS, GEM, drivers and startup code. A successful checksum covers one read, and cannot establish future retention or prevent a fault in the loader itself. Other applications, RAM sizes, ROM revisions and long-term hardware stability remain unverified.
