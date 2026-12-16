# 1040ST bench status, 16 December 2026

## Signal 6 stall and controlled comparisons, 23:48 UTC

**OBSERVATION** The physical trace from 17:27 through 23:46 UTC contains 59,927 consecutive drive calls and 73 saved TOS reports with 42 distinct byte sequences. Repeated reports can describe an earlier fault. The last bus error at 23:00:19 had PC $FE39AE, instruction $2AA8 and access address zero. The local TOS dump contains $2AA8 at $FE39A8 and the saved A5 is zero. Drives started again at 23:00:22. USB diagnostics continued through 23:48 with drive sequence 64347 unchanged since 23:00:31. The photograph shows GEM. A visible desktop and a responding Pico do not establish a responding accessory.

**VERIFIED** Hatari reproduced all 108 saved bytes for reports 36, 40 and 44 by changing bit 14 of one RAM-resident GEM instruction per run. The three unmodified comparisons continued polling. For report 46, Claude's simulated interrupt return after a warm start changed $3CDE to $7CDE. I compared both its recorded bytes and its log with the physical report, without rerunning Claude's simulation.

**VERIFIED** Idle 1 completed 12 Hatari rounds over 14,469 seconds with 691,422 MIDI clocks. Word 1 completed 40 rounds with 14,601 clocks, 12 separate quiet launches and seven status-read cases. Both playback runs returned to GEM. In the private ai-lab directory `~/.local/state/vs-studio/stability-VsGHTMsA`, the recorded run in `audit-word.command` checked 27 successful commands and created a manifest. Use `sha256sum -c --quiet WORD-SHA256` for repeat checks (exit 0, 156 files).

**UNVERIFIED** These reproductions cannot distinguish a bad read, a bad write or a persistent change in memory. Keep Signal 6 for rollback. Compare Idle 1 first on the same card and wiring before adding further changes. Check continued accessory polls, directory redraw, both transport replies, and clean Studio exit. Stop on a fresh exception or startup and preserve the trace.

## Reception and dual control, 16 December

**OBSERVATION** Booster displayed weak reception on the SC1224. The first three camera intervals from 00:57 through 02:55 UTC supplied 107 readable samples out of 108 selected at roughly one-minute intervals. The median was −75 dBm. Two samples read −82 and −85 dBm. The later failure happened in Drives, which did not supply a simultaneous signal measurement.

**VERIFIED** On the physical 1040ST, USB opened C and Wi-Fi later closed it. After a Wi-Fi silence the updated Linux relay (`1986a97`) discarded the connection and reconnected on its first retry at 11:11:03 UTC. A new request returned the expected GEM position. A subsequent two-minute comparison returned all nine USB and nine Wi-Fi status replies while the same TCP connection's retransmission counter rose from 181 to 463 bytes. No image was flashed during that check.

**VERIFIED** The separate diagnostic build (`e4dbacf`) passed the USB-only, Wi-Fi-only and mixed Hatari runs. The mixed run exercised five C directory cycles and Studio with a virtual VS-1680. On ai-lab, run `bash run-archive-guards.sh` inside `~/.local/state/vs-studio/gem-resume-UOsRCZLd`. It exited 0, including a Z3 `unsat` check of the negated distribution claims. The private `REPORT.md` there lists the samples, physical session checks, emulated inputs and a separate startup trace. The archived frames contain network information. Keep them local.

**Next reception check** Keep USB available. Compare the same status checks after changing access point placement alone. Use the radio diagnostic only on a separately approved test installation. Reception at the moment of the earlier outage and the physical cause of the saved exception remain unknown.

## Standalone comparison, 9 December

The physical 1040ST reported an empty A: directory after exiting VSREMOTE. A subsequent read of the same floppy found every byte intact. The current Studio build has also crashed with the cartridge removed. Track the directory failure and the Studio launch failure separately until a measurement connects them.

## Findings and decisions

| Question | Evidence | Decision |
| --- | --- | --- |
| Did the floppy lose files? | Marc confirmed the Fedora disk was the one removed after GEM showed zero items. A fresh direct read returned 737,280 bytes. `cmp` against the pre-test image and `fsck.fat -n` both exited 0. `mdir` listed seven files totaling 100,388 bytes. | Closed for this occurrence. Preserve the image and the physical disk for the Atari read-path test. |
| Does the SidecarTridge have to be present for Studio to crash? | Physical launch from C: with the GEM accessory disabled produced exception $03, saved PC $00019E42. Physical launch of the same PRG and RSC from the built-in drive with the cartridge removed produced bombs. The subsequent crash reader displayed exception $02, saved PC $00FCA1D0. The older v1.0.0 release previously reached Tracks from a physical floppy. | Cartridge removal did not eliminate the launch failure. The older release is a comparison build. The two fault records have different signatures. |
| Is the zero-item display normal on remote exit? | The camera captured the text remote and later the empty A: window. In Hatari a mixer change followed by Q returned to all seven files in both ST Low and ST Medium. Both writable disk images remained byte-identical. | Intermittent on hardware. In the follow-up all seven appeared immediately after Q. The original failure remains unexplained. |
| Where did the bare-machine bus error occur? | The captured instruction $8155 matches the TOS ROM word at $00FCA1CE. A traced Hatari desktop launch executed it before the GEMDOS load call, then Studio reached Tracks, Arrange and Tracks. | Physical program entry remains unobserved. A ROM address alone does not establish a Studio code defect or bad RAM. |
| Has the remote-control work advanced? | The corrected emulator completed 7,500 directory cycles. Studio completed 1,902 USB state checks and 212 idle recoveries. The cable-free emulator completed 500 Arrange/Tracks pairs. On the physical Atari the authenticated Wi-Fi path returned GEM status and menu screenshots with USB unplugged. Opening a folder later left stale icons and subsequent commands failed. | Keep the emulator fixes and retain physical stability as an open issue. |

## Standalone test history and outstanding comparison

Marc confirmed that all seven files appeared immediately on returning to GEM with Q from VSREMOTE. The 13:16 EST photo on 9 December shows 100,388 bytes in seven items. Reopening A: was unnecessary. The earlier zero-item symptom did not recur on this run. The photo is `bench-followup-wyFln5p5/03.jpg` under the media-check run.

On the following launch of the current Studio program, Marc saw two bombs. The camera captured the seven-item A: window afterward and the crash reader showing exception $04, saved PC $00012FF6, SR $0304. Record the observed count and the saved exception separately. The physical program load address and a pre-launch crash record are unavailable.

The v1.0.0 comparison image preserves the other six files from the current disk, including the resource file. It reached Tracks, Arrange and Tracks in Hatari. Its SHA-256 on ai-lab and Fedora is `73d64556384e927ea1e65b4a3ff15889773d0d1ef35a370a6ee70046b9fcffcd`. The photo, comparison image and gate are in `two-bombs-4Wq8hjhx/` under the media-check run.

The v1.0.0 image was written to the reformatted spare in Fedora's TEAC. A unique-sector test passed for all 1,440 sectors. Of three subsequent image reads without intervening writes, one matched completely and booted in Hatari. Two returned data from other tracks and ended in I/O errors at LBAs 1332 and 1368. Keep this disk out of the boot comparison until checked in an independent drive, or use the earlier working release floppy. The log is `two-bombs-4Wq8hjhx/fedora-spare-VslJBHeu/qualified-5zTYFXZI/RESULT.md` under the media-check run.

Marc supplied a different disk for the same v1.0.0 image. Formatting and all 1,440 distinct test sectors passed. The first direct block read matched and reached Tracks, Arrange and Tracks in Hatari. The second block read stopped at LBA 1332 with 98 incorrect sectors in its prefix, including 11 sectors of VSTUDIO.PRG. Two subsequent read-only SCSI passes each returned the entire image with `cmp` exit 0. This replacement is ready for a write-protected trial in the Atari's own drive. Its directory should show 85,608 bytes in seven files. The Fedora read error remains open. The run is `two-bombs-4Wq8hjhx/replacement-gTJQnJsD/qualification/RESULT.md` under the media-check run.

Marc reported the replacement working. A fresh camera frame at 14:53 EST shows Studio on Arrange at bar 1 on the SC1224. This establishes a physical launch and a rendered Arrange page. The frame does not show the path taken to Arrange or identify the binary by itself.

The next comparison is the newer standalone executable. From the same Git revision (`df08116`), `python3 build_studio.py --sidecart-control C` produced a PRG identical to the one extracted from the crash disk (65,797 bytes). `python3 build_studio.py` produced the standalone PRG (62,210 bytes). The staged `STANDALN.ST` image differs in PRG content and retains the same six companion files. A native GEM launch of that image in 1 MiB Hatari with TOS 1.00 reached Tracks, Arrange and Tracks. All seven files total 96,801 bytes. Preserve the physical release floppy as a baseline. The photo, staged image and emulator log are in `build-comparison-9cqmTwvw/` under the media-check run. The physical test of the newer standalone build is pending.

Hatari also exercised exit and relaunch from the A: window without a reboot. Both the newer standalone image and the physical crash disk's control image launched twice through GEM. Both traces recorded two `Pexec(0, "VSTUDIO.PRG", ...)` calls and two `Pterm(0)` exits. After every exit the captured directory status matched the original seven-item listing, 96,801 bytes for standalone and 100,388 for control. See `standalone-media-RNvTD7mJ/` and `control-relaunch-KesyvLfg/` under the media-check run. The standalone image staged on Fedora matched ai-lab's SHA-256. Marc identified Fedora's inserted v1.0.0 floppy as the working disk and will replace it with a spare.

After Marc inserted an erasable DD spare, Fedora verified the format and all 1,440 distinct sector patterns, then wrote the newer standalone Studio image. Two consecutive uncached reads matched all 737,280 bytes. Hatari launched the first physical read-back twice. Both exits returned to seven files totaling 96,801 bytes. This disk is ready for the cartridge-free 1040ST comparison in ST Medium. See `standalone-media-RNvTD7mJ/spare-rPlwpUXL/RESULT.md`.

Marc completed the newer standalone floppy test. Studio switched pages on the physical Atari and Q returned to all seven files. The subsequent 19:14 EST photo shows CRASHVW reporting “No saved exception.” Together with the earlier control-build failures, this result narrows the next comparison to the control build under the same cartridge-free conditions.

The prepared CTRLTEST.ST retains the seven files from the control-build crash disk and adds NOPROBE.PRG. One byte differs between the two 65,797-byte executables. It makes studio_control_open return before opening the C: mailbox. On one 1 MiB Hatari boot from this image, both programs switched Tracks → Arrange → Tracks and exited with Pterm(0). The trace shows zero mailbox opens for NOPROBE and one for VSTUDIO. For the physical test, boot without the cartridge, open NOPROBE first, then the original VSTUDIO from the same directory. If either bombs, inspect CRASHVW before another launch or reset. See `standalone-bench-quaqV6cy/RESULT.md` under the media-check run.

If the empty-directory symptom recurs, record the counts before and after a single reopen in the same boot. If it stays empty, compare the Atari's raw root-directory read with a GEMDOS directory search. The full Fedora read already established that the files survived the original occurrence.

For each subsequent bench entry, record the build, boot drive, cartridge and USB state, resolution, operator action, observed result and evidence location. Repeat an existing setup when a new measurement can distinguish the remaining explanations.

## Evidence locations

Raw runs live on ai-lab under `~/.local/state/vs-studio/`. The comparison floppy SHA-256 is `2b39858f307239be8af69c1dd3600e47670b7710e28d4ba4e00368862747ab1e`.

* The physical release launch photo is `bare-gem-2o8PdK3G/tracks-from-floppy.jpg`. The endurance audit is `overnight-DeepPUQV/final-audit-LakP8m8W/RESULTS.md`.
* The physical Wi-Fi run is `remote-fix-7gWDtphk/install-151-FMWarqWt/RESULT.md`. Beneath that installation, `physical-EJJ4KC3X/mouse-physical-zDRVeMFe/RESULT.md` records the cartridge launch.
* Beneath that mouse run, `same-build/media-check-Tp436nlW/` contains the bare-machine report in `floppy-boot-wNLIXMdB/RESULT.md`, the empty-directory comparison in `empty-a-fLjgAbMh/RESULT.md`, and the subsequent independent disk read in `fedora-recheck-DU7CQ5E9/verification.log`.

## Gaps / not covered

The physical cause of the empty listing, the origin of the invalid ROM access, and the relationship between the two physical crashes are open. Long-session stability of both remote transports on the physical Atari remains unverified. The disk read-back establishes the contents of this floppy at the time of the read.
