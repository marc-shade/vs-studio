# 1040ST bench status, 9 December 2026

The physical 1040ST reported an empty A: directory after exiting VSREMOTE. A subsequent read of the same floppy found every byte intact. The current Studio build has also crashed with the cartridge removed. Track the directory failure and the Studio launch failure separately until a measurement connects them.

## Findings and decisions

| Question | Evidence | Decision |
| --- | --- | --- |
| Did the floppy lose files? | Marc confirmed the Fedora disk was the one removed after GEM showed zero items. A fresh direct read returned 737,280 bytes. `cmp` against the pre-test image and `fsck.fat -n` both exited 0. `mdir` listed seven files totaling 100,388 bytes. | Closed for this occurrence. Preserve the image and the physical disk for the Atari read-path test. |
| Does the SidecarTridge have to be present for Studio to crash? | Physical launch from C: with the GEM accessory disabled produced exception $03, saved PC $00019E42. Physical launch of the same PRG and RSC from the built-in drive with the cartridge removed produced bombs. The subsequent crash reader displayed exception $02, saved PC $00FCA1D0. The older v1.0.0 release previously reached Tracks from a physical floppy. | Cartridge removal did not eliminate the launch failure. The older release is a comparison build. The two fault records have different signatures. |
| Is the zero-item display normal on remote exit? | The camera captured the text remote and later the empty A: window. In Hatari a mixer change followed by Q returned to all seven files in both ST Low and ST Medium. Both writable disk images remained byte-identical. | Open on hardware. The physical desktop resembled ST Low. Record the actual setting on the next run. |
| Where did the bare-machine bus error occur? | The captured instruction $8155 matches the TOS ROM word at $00FCA1CE. A traced Hatari desktop launch executed it before the GEMDOS load call, then Studio reached Tracks, Arrange and Tracks. | Physical program entry remains unobserved. A ROM address alone does not establish a Studio code defect or bad RAM. |
| Has the remote-control work advanced? | The corrected emulator completed 7,500 directory cycles. Studio completed 1,902 USB state checks and 212 idle recoveries. The cable-free emulator completed 500 Arrange/Tracks pairs. On the physical Atari the authenticated Wi-Fi path returned GEM status and menu screenshots with USB unplugged. Opening a folder later left stale icons and subsequent commands failed. | Keep the emulator fixes and retain physical stability as an open issue. |

## Next hardware test

At 13:16 EST on 9 December the physical GEM window showed A: with 100,388 bytes in seven items, matching Fedora's listing. The camera started with the window already open. The count immediately after Q remains the observation that distinguishes the cases below. The photo is `bench-followup-wyFln5p5/03.jpg` under the media-check run.

Use the same verified floppy in the built-in A: drive with the cartridge out. Record GEM's resolution in Set Preferences. Use ST Medium, leave the desktop preferences unsaved, and record the directory count before launching anything. Open VSREMOTE, exit with Q, and record the count again. If GEM shows zero, close and reopen A: once in the same session and capture the result.

* **Zero before launch:** The baseline directory read already fails. Investigate Atari-side floppy reads before testing either application.
* **Seven before Q, zero afterward, seven after reopening:** The same Atari session recovered the listing. Next compare the GEM refresh with a fresh directory search.
* **Seven before Q, zero afterward and after reopening:** Preserve that boot state. The next diagnostic should compare a raw root-directory read in the Atari with a GEMDOS directory search. A second Fedora reread alone cannot distinguish those paths.
* **Seven throughout:** The empty-directory symptom did not recur under those conditions. Move to the Studio launch comparison in confirmed Medium, using the known-working release as the control.

For each subsequent bench entry, record the build, boot drive, cartridge and USB state, resolution, operator action, observed result and evidence location. Repeat an existing setup when a new measurement can distinguish the remaining explanations.

## Evidence locations

Raw runs live on ai-lab under `~/.local/state/vs-studio/`. The comparison floppy SHA-256 is `2b39858f307239be8af69c1dd3600e47670b7710e28d4ba4e00368862747ab1e`.

* The physical release launch photo is `bare-gem-2o8PdK3G/tracks-from-floppy.jpg`. The endurance audit is `overnight-DeepPUQV/final-audit-LakP8m8W/RESULTS.md`.
* The physical Wi-Fi run is `remote-fix-7gWDtphk/install-151-FMWarqWt/RESULT.md`. Beneath that installation, `physical-EJJ4KC3X/mouse-physical-zDRVeMFe/RESULT.md` records the cartridge launch.
* Beneath that mouse run, `same-build/media-check-Tp436nlW/` contains the bare-machine report in `floppy-boot-wNLIXMdB/RESULT.md`, the empty-directory comparison in `empty-a-fLjgAbMh/RESULT.md`, and the subsequent independent disk read in `fedora-recheck-DU7CQ5E9/verification.log`.

## Gaps / not covered

The physical cause of the empty listing, the origin of the invalid ROM access, and the relationship between the two physical crashes are open. Long-session stability of both remote transports on the physical Atari remains unverified. The disk read-back establishes the contents of this floppy at the time of the read.
