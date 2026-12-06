"""Exercise VS Studio through GEM, emulated DIN MIDI, mouse and joystick port 1.

Use --rom with a TOS 1.00 ROM and --xvfb when Xvfb is outside PATH.
All disk writes go to a private copy. Print its location for inspecting the
screenshots, MIDI bytes, resulting session files and GEMDOS trace.
"""
import argparse
import json
import os
import re
import shutil
import struct
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from threading import Event
from contextlib import ExitStack
from pathlib import Path

from PIL import Image
from Xlib import X, XK, display
from Xlib.ext import xtest


def until(predicate, message, seconds=12):
    deadline = time.monotonic() + seconds
    while not predicate():
        if time.monotonic() >= deadline:
            raise RuntimeError(message)
        time.sleep(0.05)


def stop(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()


def roland_data(offset, values, block=2, bank=6):
    body = bytes((block, bank, offset, *values))
    return bytes.fromhex("f0 41 10 00 0e 12") + body + bytes(((-sum(body)) & 127, 247))


class Bench:
    def __init__(self, folder, connection, midi):
        self.folder = folder
        self.display = connection
        self.root = connection.screen().root
        self.window = next(w for w in self.root.query_tree().children
                           if w.get_attributes().map_state == X.IsViewable
                           and w.get_geometry().width == 640)
        self.window.set_input_focus(X.RevertToParent, X.CurrentTime)
        self.display.sync()
        self.midi = midi

    def control(self, line):
        with (self.folder / "control").open("w") as fifo:
            fifo.write(line + "\n")
        time.sleep(.06)

    def key(self, char):
        self.control("hatari-event keypress " + char)
        time.sleep(.35)

    def move(self, x, y):
        point = self.root.translate_coords(self.window, x, y * 2)
        xtest.fake_input(self.display, X.MotionNotify, root=self.root, x=point.x, y=point.y)
        self.display.sync()
        time.sleep(.22)

    def button(self, down, number=1):
        xtest.fake_input(self.display, X.ButtonPress if down else X.ButtonRelease, number)
        self.display.sync()
        time.sleep(.3)

    def walk_mouse(self, x, y):
        # An ST mouse sends relative motion. Walk the host pointer to its target
        # so a single desktop warp cannot saturate an IKBD displacement.
        pointer = self.window.query_pointer()
        start_x, start_y = pointer.win_x, pointer.win_y // 2
        steps = max(1, (max(abs(x - start_x), abs(y - start_y) * 2) + 79) // 80)
        for step in range(1, steps + 1):
            self.move(
                start_x + (x - start_x) * step // steps,
                start_y + (y - start_y) * step // steps,
            )

    def click(self, x, y):
        # A prior correction can leave the host pointer offset from the GEM
        # arrow. For consecutive presses on the same control, keep it there.
        if getattr(self, "last_target", None) != (x, y):
            self.walk_mouse(x, y)
        # The host pointer and the emulated mouse can diverge after a large
        # relative motion. Verify where GEM puts the arrow before pressing.
        for attempt in range(5):
            # A screenshot or floppy trap can leave old coordinates in AES
            # intout. Observe a fresh graf_mkstate even if those old words
            # already match the target.
            self.track_gem_pointer()
            gx, gy = self.gem_pointer()
            with (self.folder / "mouse.jsonl").open("a") as log:
                log.write(
                    json.dumps(dict(target=[x, y], guest=[gx, gy], attempt=attempt))
                    + "\n"
                )
            if abs(gx - x) <= 1 and abs(gy - y) <= 1:
                break
            pointer = self.window.query_pointer()
            dest_x = pointer.win_x + x - gx
            dest_y = pointer.win_y // 2 + y - gy
            # SDL stops delivering motion when the host pointer leaves the
            # window. Reconcile an offset at the opposite edge, where the
            # guest cursor also clamps, then measure its position again.
            if not (0 <= dest_x <= 639 and 0 <= dest_y <= 199):
                self.walk_mouse(639 if dest_x < 0 else 0 if dest_x > 639 else pointer.win_x,
                                199 if dest_y < 0 else 0 if dest_y > 199 else pointer.win_y // 2)
            else:
                self.walk_mouse(dest_x, dest_y)
        else:
            raise AssertionError(f"GEM pointer at {(gx, gy)} before click on {(x, y)}")
        self.button(True)
        self.button(False)
        self.last_target = (x, y)

    def joystick(self, key):
        code = self.display.keysym_to_keycode(XK.string_to_keysym(key))
        xtest.fake_input(self.display, X.KeyPress, code)
        self.display.sync()
        time.sleep(.2)
        xtest.fake_input(self.display, X.KeyRelease, code)
        self.display.sync()
        time.sleep(.5)

    def sent(self):
        return (self.folder / "out.bin").read_bytes()

    def trace(self):
        return (self.folder / "trace.log").read_text()

    def track_gem_pointer(self):
        # Read the address of AES intout at graf_mkstate's trap. Both that call
        # and evnt_multi return the guest pointer coordinates in words 1 and 2.
        commands = self.folder / "get-aes.ini"
        commands.write_text("savebin aes-parameters.bin d1 #24\n")
        pb = self.folder / "aes-parameters.bin"
        previous = pb.stat().st_mtime_ns if pb.exists() else None
        self.control("hatari-debug b AesOpcode = #79 :once :trace :file " + str(commands))
        until(lambda: pb.exists() and pb.stat().st_mtime_ns != previous and pb.stat().st_size == 24, "Missing GEM mouse parameter block")
        self.mouse_output = struct.unpack_from(">I", pb.read_bytes(), 12)[0] + 2

    def gem_pointer(self):
        path = self.folder / "mouse-position.bin"
        previous = path.stat().st_mtime_ns if path.exists() else None
        self.control(f"hatari-debug savebin mouse-position.bin 0x{self.mouse_output:x} #4")
        until(lambda: path.exists() and path.stat().st_mtime_ns != previous
              and path.stat().st_size == 4, "No GEM mouse position")
        return struct.unpack(">HH", path.read_bytes())

    def screenshot(self, name):
        path = self.folder / (name + ".png")
        previous = path.stat().st_mtime_ns if path.exists() else None
        self.control("hatari-debug screenshot " + name + ".png")

        def frame_written():
            if not path.exists() or path.stat().st_mtime_ns == previous:
                return False
            # Hatari creates the file before libpng writes the last chunk.
            return path.read_bytes().endswith(bytes.fromhex("00000000 49454e44 ae426082"))

        until(frame_written, name)
        with Image.open(path) as frame:
            return frame.convert("RGB")

    def expect(self, name, condition):
        if not condition:
            self.control("hatari-debug screenshot failed.png")
            raise AssertionError(name)
        print("PASS", name, flush=True)

    def exchange(self, name, action, expected):
        offset = len(self.sent())
        action()
        self.expect(name, self.sent()[offset:] == expected)

    def receive(self, packet):
        os.write(self.midi, packet)
        time.sleep(.45)

    def point_at_program(self, program="VSTUDIO.PRG"):
        # The bench DESKTOP.INF opens A: in an eight-column icon window.
        # GEM lists directories first, then files by name. Saved sessions
        # and joystick settings can move the program into the second row.
        listing = subprocess.check_output(
            ["mdir", "-b", "-i", self.folder / "studio.st", "::*"], text=True
        ).splitlines()
        icons = sorted(listing, key=lambda name: (not name.endswith("/"), name.upper()))
        row, column = divmod(icons.index("::/" + program), 8)
        # The last icon straddles the right edge of the window. Aim at
        # its visible left side, inside the file area before the scrollbar.
        horizontal = (min(592, 104 + 72 * column) - 320) // 8
        vertical = (52 + 40 * row - 100) // 8
        self.control("hatari-event keydown 0x38")
        for scan, distance in (("0x4d" if horizontal >= 0 else "0x4b", horizontal),
                               ("0x50" if vertical >= 0 else "0x48", vertical)):
            for _ in range(abs(distance)):
                self.control("hatari-event keypress " + scan)
        self.control("hatari-event keyup 0x38")

    def launch(self):
        self.point_at_program()
        self.control("hatari-event doubleclick")
        until(lambda: re.search(r'Pexec\(0, "(?:A:\\)?VSTUDIO\.PRG"', self.trace()),
              "GEM did not launch the PRG")
        time.sleep(1.3)
        self.control("hatari-option --fast-forward off")
        until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7") in self.sent(),
              "Application did not finish initial mixer read", 20)
        for point in ((4, 4), (634, 195), (0, 0)):
            self.move(*point)
        self.track_gem_pointer()

    def exercise_takes(self):
        read_all = bytes.fromhex("f0 41 10 00 0e 11 02 00 00 00 00 20 5e f7")
        read_last = bytes.fromhex("f0 41 10 00 0e 11 02 00 1f 00 00 01 5e f7")
        self.exchange("Takes opens with a read of all 16 statuses and V-Tracks",
                      lambda: self.click(462, 5), read_all)
        # Withhold the initial reply. Only the same read may be retried.
        first_read = len(self.sent())
        until(lambda: len(self.sent()) >= first_read + 2*len(read_all),
              "Missing bounded V-Track read retries", 12)
        self.expect("missing V-Track data retries two reads without writes",
                    self.sent()[first_read:] == read_all * 2)
        self.click(110, 34)  # Tracks 9-16
        self.exchange("picking track 16 take 16 sends no MIDI",
                      lambda: self.click(610, 164), b"")
        reply = roland_data(16, [0] * 15 + [3], bank=0)
        damaged = bytearray(reply)
        damaged[-2] ^= 1
        self.receive(damaged)
        self.exchange("an unconfirmed V-Track permits only a read",
                      lambda: self.click(287, 34), read_all)
        self.exchange("VS V-Track reply has no echo", lambda: self.receive(reply), b"")
        self.move(635, 172)
        self.control("hatari-debug screenshot takes.png")
        until(lambda: (self.folder / "takes.png").exists(), "Missing Takes screenshot")
        with Image.open(self.folder / "takes.png") as screenshot:
            pixels = screenshot.convert("RGB")
        self.expect("Takes grid distinguishes active 4 from selected 16 on track 16",
                    pixels.getpixel((235, 328)) == (0, 170, 136)
                    and pixels.getpixel((600, 328)) == (238, 102, 0)
                    and pixels.getpixel((610, 328)) == (238, 238, 204))
        self.receive(bytes([250]))
        self.exchange("V-Track apply blocked during playback",
                      lambda: self.click(288, 34), b"")
        self.receive(bytes([252]))
        self.exchange("Apply writes V-Track 16 to track 16 and queries it",
                      lambda: self.click(288, 34), roland_data(31, [15], bank=0) + read_last)
        self.exchange("pending V-Track write is not repeated",
                      lambda: self.click(288, 34), b"")
        self.receive(roland_data(31, [15], bank=0))
        self.exchange("confirmed take is not rewritten", lambda: self.click(288, 34), b"")
        self.exchange("joystick stages previous take", lambda: self.joystick("Left"), b"")
        self.exchange("joystick selection applies to the same track",
                      lambda: self.click(288, 34), roland_data(31, [14], bank=0) + read_last)
        # The recorder can decline an edit. Keep its reported value visible.
        self.receive(roland_data(31, [8], bank=0))
        self.move(635, 172)
        self.control("hatari-debug screenshot take-reply.png")
        with Image.open(self.folder / "take-reply.png") as screenshot:
            pixels = screenshot.convert("RGB")
        self.expect("recorder reply overrides the requested take",
                    pixels.getpixel((390, 328)) == (0, 170, 136)
                    and pixels.getpixel((580, 328)) == (238, 238, 204))
        self.exchange("manual read requests status and takes again",
                      lambda: self.click(204, 33), read_all)
        bulk = roland_data(0, [1] * 15 + [2] + list(range(16)), bank=0)
        self.exchange("combined status and V-Track dump has no echo",
                      lambda: self.receive(bulk), b"")
        self.move(635, 172)
        read_position = len(self.sent())
        def bulk_displayed():
            nonlocal read_position
            later = self.sent()[read_position:]
            if later:
                assert later == read_all, "Only a V-Track read can be retried"
                read_position += len(later)
                self.receive(bulk)
            frame = self.screenshot("takes-bulk")
            return all(frame.getpixel((144 + (row + 8) * 31, 132 + row * 28))
                       == (0, 170, 136) for row in range(8))
        until(bulk_displayed, "Visible V-Track selection differs from the recorder dump")
        print("PASS all eight visible active takes follow the recorder dump")

    def exercise_midi_burst(self, count):
        self.launch()
        self.click(462, 5)
        self.move(635, 172)
        self.control("hatari-debug trace gemdos,midi,midi_raw")
        expected = bytearray()
        missed = []
        for index in range(count):
            value = (index + 1) % 16
            packet = roland_data(0, [1] * 16 + [value] * 16, bank=0)
            expected.extend(packet)
            os.write(self.midi, packet)
            time.sleep(.23)

            def updated():
                image = self.screenshot("burst-takes")
                return all(image.getpixel((144 + value * 31, 132 + row * 28)) ==
                           (0, 170, 136) for row in range(8))

            try:
                until(updated, "Waiting for all eight displayed V-Tracks", 1.5)
            except RuntimeError:
                missed.append(index + 1)
        self.control("hatari-debug trace gemdos,midi")
        self.control("hatari-shortcut quit")
        trace = self.trace()
        wire = bytes(int(v, 16) for v in re.findall(r"MIDI: read byte -> \$([\da-fA-F]+)", trace))
        chip = bytes(int(v, 16) for v in re.findall(r"midi read fffc06 rdr=0x([\da-fA-F]+)", trace))
        print(f"{count} bulk messages, {len(expected)} sent bytes, {len(wire)} Hatari input bytes, "
              f"{len(chip)} Atari ACIA reads, missed screen updates {missed}", flush=True)
        assert wire == expected and chip == expected and not missed

    def exercise_mixer_restart(self):
        # Withhold the first track level dump, truncate the track pan dump,
        # and keep input 10 silent until the operator requests another read.
        values = {
            32: [0, 127, 87, 48, 96, 64, 3, 101, 28, 52, 107, 22, 79, 12, 46, 99],
            96: list(range(10, 122, 7)),
            48: list(range(7, 107, 10)),
            112: list(range(120, 20, -10)),
        }
        quit_reader, allow_input_10 = Event(), Event()
        reads = []

        def recorder():
            offset = 0
            while not quit_reader.wait(.005):
                if not (self.folder / "out.bin").exists():
                    continue
                data = self.sent()[offset:]
                while len(data) >= 14:
                    req, data = data[:14], data[14:]
                    offset += 14
                    assert req[:6] == bytes.fromhex("f0 41 10 00 0e 11"), req.hex()
                    assert req[-1] == 247 and sum(req[6:-1]) % 128 == 0, req.hex()
                    if req[6:8] != bytes([2, 6]):
                        continue
                    start, n = req[8], req[11]
                    base = next((b for b, v in values.items() if b <= start < b+len(v)), None)
                    if base is None:
                        continue
                    reads.append((start, n))
                    if base == 32 and n == 16:
                        # An unsolicited panel CC supplies just track 3.
                        os.write(self.midi, bytes([0xb2, 7, values[32][2]]))
                        continue
                    end = min(start+n, base+len(values[base]))
                    if base == 96 and start == 96 and n == 16:
                        start += 5
                    if base == 48 and not allow_input_10.is_set():
                        end = min(end, 57)
                    if base == 32 and start == 32 and n > 1:
                        continue
                    if start < end:
                        os.write(self.midi, roland_data(start, values[base][start-base:end-base]))

        def check_strips(name, base, pan_base, first, count):
            def matches():
                image = self.screenshot(name)
                for col in range(count):
                    ch = first + col
                    level, pan = values[base][ch], values[pan_base][ch]
                    x = col * 80
                    cyan = (0, 170, 136)
                    rows = [y for y in range(70, 135) if image.getpixel((x+18, 2*y)) == cyan]
                    top = 70 + (127-level)*61//127
                    missing = base == 48 and ch == 9 and not allow_input_10.is_set()
                    if rows != ([] if missing else list(range(top, top+4))):
                        return False
                    if image.getpixel((x+5+(pan-1)*66//126, 328)) != cyan:
                        return False
                return True
            until(matches, name, 5)
            print("PASS", name, flush=True)

        with ThreadPoolExecutor(max_workers=1) as pool:
            worker = pool.submit(recorder)
            try:
                desktop = self.screenshot("gem-before-first-launch")
                self.launch()
                check_strips("untouched-tracks-1-8", 32, 96, 0, 8)
                self.click(160, 181)
                check_strips("untouched-tracks-9-16", 32, 96, 8, 8)
                self.click(265, 181)
                check_strips("untouched-inputs-1-8", 48, 112, 0, 8)
                self.click(265, 181)
                check_strips("silent-input-has-no-invented-level", 48, 112, 8, 2)
                self.expect("lost and partial dumps retried down to individual missing controls",
                            (32, 1) in reads and (57, 1) in reads
                            and any(96 <= a < 101 and n <= 5 for a, n in reads)
                            and all(not (a <= 34 < a+n) for a, n in reads if 32 <= a < 48 and n < 16))
                self.exchange("silent recorder has bounded recovery", lambda: time.sleep(2), b"")
                allow_input_10.set()
                self.exchange("strip heading selects without starting any MIDI read",
                              lambda: self.click(124, 31), b"")
                self.click(370, 5)
                self.click(588, 148)
                self.key("0x02")
                check_strips("explicit-Read-mix-recovers-input-without-touching-slider", 48, 112, 8, 2)
                self.expect("only complete read requests went out",
                            len(self.sent()) % 14 == 0 and all(
                                self.sent()[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                for i in range(0, len(self.sent()), 14)))

                # Return to GEM, change recorder levels while Studio is closed,
                # and launch the same PRG again from the same floppy.
                self.click(320, 100)  # empty area beside inputs 9 and 10
                trace_offset = len(self.trace())
                self.key("q")
                until(lambda: "Pterm" in self.trace()[trace_offset:], "Studio did not exit to GEM")
                values[32][:8] = [127, 0, 13, 21, 36, 61, 79, 97]
                offset = len(self.sent())
                # GEM rebuilds the disk window after Pterm. Its pointer may
                # return at a different position from the original cold boot.
                region = (70, 28, 400, 60)
                until(lambda: self.screenshot("gem-before-relaunch").crop(region).tobytes() ==
                      desktop.crop(region).tobytes(), "GEM did not restore the disk window", 18)
                self.control("hatari-event keydown 0x38")
                for scan, steps in (("0x4b", 82), ("0x50", 27), ("0x4d", 40), ("0x48", 12)):
                    for _ in range(steps):
                        self.control("hatari-event keypress " + scan)
                self.control("hatari-event keyup 0x38")
                self.point_at_program()
                self.screenshot("gem-relaunch-pointer")
                self.control("hatari-event doubleclick")
                until(lambda: 'Pexec(0, "VSTUDIO.PRG"' in self.trace()[trace_offset:], "GEM did not reopen Studio")
                until(lambda: bytes.fromhex("f0 41 10 00 0e 11 02 11 01 00 00 01 6b f7")
                      in self.sent()[offset:], "Second launch did not finish the reads", 22)
                check_strips("reopened-program-shows-new-recorder-levels", 32, 96, 0, 8)
                sent = self.sent()[offset:]
                self.expect("reopening only reads the recorder",
                            len(sent) % 14 == 0 and all(sent[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                                        for i in range(0, len(sent), 14)))
            finally:
                quit_reader.set()
                worker.result()
        self.control("hatari-shortcut quit")

    def exercise_mixer_input(self, diagnostic):
        self.launch()
        if diagnostic:
            until(lambda: 'Frename("MIX01.TMP", "MIX01.JSN")' in self.trace(),
                  "Missing automatic startup capture", 25)
            time.sleep(1.5)
            self.key("l")
        def highlighted(label, screenshot, coordinate):
            # Wait for the 8 MHz ST to present its next complete framebuffer.
            began = time.monotonic()
            until(lambda: self.screenshot(screenshot).getpixel(coordinate) == (0, 170, 136), label, 4)
            print(f"PASS {label} ({time.monotonic()-began:.2f} s to observe)", flush=True)

        self.key("0x03")
        highlighted("keyboard opens Arrange before incoming fader traffic", "keys-quiet", (181, 2))
        self.key("0x02")
        highlighted("keyboard returns to Tracks before incoming fader traffic", "keys-quiet-tracks", (96, 2))
        offset = len(self.sent())
        finish = Event()

        def faders():
            level = 0
            while not finish.wait(.03):
                # Running-status fader changes and real-time clocks across
                # four strips while the other tracks await parameter data.
                packet = b"".join(bytes((0xb0+ch, 7, level, 248, 7, (level+1) % 128))
                                  for ch in range(4))
                os.write(self.midi, packet)
                level = (level+2) % 128

        with ThreadPoolExecutor(max_workers=1) as pool:
            sender = pool.submit(faders)
            try:
                self.key("u")  # Explicit read while several positions are unknown.
                self.click(25, 31)
                self.key("0x03")
                highlighted("keyboard opens Arrange during recorder fader traffic", "keys-live", (181, 2))
                self.key("0x02")
                highlighted("keyboard returns to Tracks during fader traffic", "tracks-live", (96, 2))
                self.click(445, 31)
                highlighted("mouse selects track 6 during incomplete reads and fader traffic", "mouse-live", (404, 52))
                self.joystick("Right")
                highlighted("joystick selects track 7 while recorder faders move", "stick-live", (484, 52))
                self.click(125, 31)
            finally:
                finish.set()
                sender.result()
        levels = roland_data(32, [127, 0, 64, 16])
        self.receive(levels)
        until(lambda: self.screenshot("faders-final").getpixel((18, 142)) == (0, 170, 136),
              "Recorder fader did not reach the screen")
        sent = self.sent()[offset:]
        self.expect("explicit refresh, header selections and incoming faders produced only reads", bool(sent)
                    and len(sent) % 14 == 0 and all(sent[i:i+6] == bytes.fromhex("f0 41 10 00 0e 11")
                                                   for i in range(0, len(sent), 14)))
        if diagnostic:
            until(lambda: 'Frename("MIX02.TMP", "MIX02.JSN")' in self.trace(), "Missing second trace", 35)
            time.sleep(2)
        self.key("q")
        until(lambda: "Pterm(0)" in self.trace(), "Studio failed to exit normally")
        self.control("hatari-shortcut quit")

    def exercise(self):
        self.launch()
        self.exchange("unknown arm state requests track status without writing",
                      lambda: self.click(20, 45), bytes.fromhex("f0 41 10 00 0e 11 02 00 00 00 00 01 7d f7"))
        self.receive(roland_data(0, [1], bank=0))
        self.exchange("mouse arms track 1", lambda: self.click(20, 45), bytes.fromhex("b0 03 40"))
        self.exchange("same Arm button disarms track 1", lambda: self.click(20, 45), bytes.fromhex("b0 03 20"))
        self.receive(roland_data(0, [0x22], bank=0))
        self.exchange("recorder's externally armed track returns to Play",
                      lambda: self.click(20, 45), bytes.fromhex("b0 03 20"))
        self.exchange("status label sends nothing", lambda: self.click(20, 57), b"")
        offset = len(self.sent())
        self.move(23, 133)
        self.button(True)
        self.move(23, 101)
        self.move(23, 70)
        self.button(False)
        drag = self.sent()[offset:]
        self.expect("fader drag sends endpoints and intermediate values",
                    drag[:3] == bytes.fromhex("b0 07 00") and drag[-3:] == bytes.fromhex("b0 07 7f")
                    and len(drag) >= 9)
        self.exchange("incoming CC and meter have no echo",
                      lambda: self.receive(bytes.fromhex("b1 07 40 af 00 2d")), b"")
        self.joystick("Right")
        self.exchange("joystick trims track 2", lambda: self.joystick("Up"), bytes.fromhex("b1 07 41"))
        for cmd in (3, 1):
            self.exchange("fire sends MMC " + str(cmd), lambda: self.joystick("Control_R"),
                          bytes((240, 127, 16, 6, cmd, 247)))
        for cmd in (3, 1):
            offset = len(self.sent())
            self.button(True, 3)
            self.button(False, 3)
            self.expect("right mouse sends MMC " + str(cmd),
                        self.sent()[offset:] == bytes((240, 127, 16, 6, cmd, 247)))
        self.key("r")
        self.exchange("declining Record sends nothing", lambda: self.key("n"), b"")
        for key, cmd in (("r", None), ("y", 6), ("o", 7), ("s", 1)):
            self.exchange("transport key " + key, lambda: self.key(key),
                          bytes((240, 127, 16, 6, cmd, 247)) if cmd else b"")
        self.receive(bytes.fromhex("f1 04 f1 11 f1 23 f1 32 f1 42 f1 51 f1 61 f1 72"))
        self.move(635, 193)
        self.control("hatari-debug screenshot tracks.png")
        # Track 1 and input 1 have independent meter IDs. 0x35 (-0.25 dB)
        # is the first amber step. Values above 0x36 are undocumented.
        self.exchange("input meter data has no MIDI echo",
                      lambda: self.receive(bytes.fromhex("af 10 35 19 1b 10 7f")), b"")

        def meter_height(name, column, reading, color):
            def drawn():
                frame = self.screenshot(name)
                x = 75 + column * 80
                colored = [y for y in range(78, 134) if frame.getpixel((x, 2*y)) == color]
                return colored == list(range(133-reading, 133))

            until(drawn, name)
            print("PASS", name, flush=True)

        meter_height("track-1-meter", 0, 45, (0, 170, 136))
        self.click(259, 181)
        meter_height("input-1-meter", 0, 53, (238, 102, 0))
        self.click(259, 181)
        meter_height("input-10-meter", 1, 27, (0, 170, 136))
        self.click(579, 182)
        self.click(405, 32)
        route = roland_data(32, [0] * 16, bank=7)
        damaged = bytearray(route)
        damaged[-2] ^= 1
        self.receive(damaged)
        request = bytes.fromhex("f0 41 10 00 0e 11 02 07 20 00 00 10 47 f7")
        self.exchange("invalid routing reply permits only a fresh read",
                      lambda: self.click(27, 77), request)
        self.receive(route)
        self.exchange("routing edit and read-back request", lambda: self.click(27, 77),
                      roland_data(32, [1], bank=7) + request)
        self.click(468, 181)
        effect = bytearray(128)
        effect[1] = 1  # Delay
        self.receive(roland_data(0, effect, block=4, bank=0))
        offset = len(self.sent())
        self.click(380, 162)
        self.expect("Delay switch writes both parameter bytes",
                    self.sent()[offset:].startswith(roland_data(14, [0, 1], block=4, bank=0)))
        self.click(369, 5)
        offset = len(self.sent())
        self.click(234, 149)
        levels = roland_data(32, range(16))
        pans = roland_data(96, range(46, 62))
        reads={bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 10 48 f7"):levels,
               bytes.fromhex("f0 41 10 00 0e 11 02 06 60 00 00 10 08 f7"):pans}
        def return_requested_snapshot():
            nonlocal offset
            packet=self.sent()[offset:offset+14]
            if len(packet)==14:
                assert packet in reads,packet.hex(" ")
                offset+=14
                self.receive(reads[packet])
            return 'Frename("VSMIX.TMP", "VSMIX.SYX")' in self.trace()
        until(return_requested_snapshot,"Snapshot save timed out",30)
        time.sleep(2)
        self.click(345, 147)
        offset = len(self.sent())
        self.key("y")
        until(lambda: len(self.sent()) >= offset + 54, "Snapshot recall timed out")
        self.expect("snapshot round trip", self.sent()[offset:] == levels + pans)
        self.click(287, 4)
        self.click(56, 165)
        self.control("hatari-debug screenshot editor.png")
        self.click(370, 4)
        self.click(480, 148)
        self.expect("Session enables and queries Roland meter transmission",
                    roland_data(0x55, [1], block=0, bank=6) in self.sent()
                    and bytes.fromhex("f0 41 10 00 0e 11 00 06 55 00 00 01 24 f7") in self.sent())
        self.click(241, 82)
        self.click(30, 16)
        self.key("p")
        self.receive(bytes.fromhex("92 43 5a"))
        self.receive(bytes.fromhex("82 43 00"))
        self.receive(bytes.fromhex("af 36 03 ae 36 03"))
        self.receive(roland_data(0x55, [0], block=0, bank=6))
        self.receive(bytes.fromhex("af 21 02"))
        self.key("s")
        self.click(227, 41)
        until(lambda: 'Frename("SONG1.TMP", "SONG1.MID")' in self.trace(), "MIDI save timed out", 18)
        time.sleep(2)
        self.click(307, 40)
        time.sleep(4)
        offset = len(self.sent())
        self.click(30, 16)
        self.key("p")
        until(lambda: bytes.fromhex("af 21 02") in self.sent()[offset:],
              "Timed keyboard pressure missing from replay", 8)
        self.key("s")
        playback = self.sent()[offset:]
        self.expect("saved editor note and captured take play after reload",
                    all(bytes.fromhex(msg) in playback for msg in
                        ("90 3c 60", "80 3c 00", "92 43 5a", "82 43 00")))
        self.expect("reloaded keyboard pressure plays without a malformed meter event",
                    bytes.fromhex("ae 36 03") in playback and bytes.fromhex("af 21 02") in playback
                    and bytes.fromhex("af 36 03") not in playback)
        self.click(30, 16)
        self.click(241, 82)
        self.click(76, 82)
        self.exchange("external clock waits for VS Start", lambda: self.key("p"),
                      bytes.fromhex("f0 7f 10 06 03 f7"))
        offset = len(self.sent())
        self.receive(bytes([250] + [248] * 12 + [252]))
        returned = self.sent()[offset:]
        self.expect("VS Start and clock drive editor note and release",
                    bytes.fromhex("90 3c 60") in returned and bytes.fromhex("80 3c 00") in returned
                    and bytes.fromhex("f0 7f") not in returned)
        self.exercise_takes()
        self.key("q")
        self.control("hatari-shortcut quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rom", required=True, type=Path)
    parser.add_argument("--xvfb", default="Xvfb")
    parser.add_argument("--disk", type=Path, default=Path(__file__).with_name("VSTUDIO.ST"),
                        help="release image or physical floppy read-back to exercise")
    parser.add_argument("--identity", action="store_true", help="verify recorder identification on screen")
    parser.add_argument("--transport-timing", action="store_true", help="test the VSREMOTE.TOS MIDI timing display")
    parser.add_argument("--soak-minutes", type=int, help="run one uninterrupted session against the virtual recorder")
    parser.add_argument("--sidecart-control", action="store_true", help="exercise the VSCTRL.ST serial bridge")
    parser.add_argument("--burst", type=int, metavar="COUNT",
                        help="trace incoming bulk MIDI packets through the serial chip and the Takes display")
    parser.add_argument("--mixer-restart", action="store_true",
                        help="exercise automatic mixer reads with missing and partial replies")
    parser.add_argument("--mixer-input", choices=["release", "trace"],
                        help="exercise mouse, keyboard and joystick while receiving fader data")
    args = parser.parse_args()
    if args.soak_minutes is not None and args.soak_minutes < 1:
        parser.error("--soak-minutes must be positive")
    if args.burst is not None and args.burst < 1:
        parser.error("--burst must be at least 1")
    folder = Path(tempfile.mkdtemp(prefix="vs-studio-test-"))
    print("Test evidence", folder, flush=True)
    disk = folder / "studio.st"
    shutil.copyfile(args.disk, disk)
    os.mkfifo(folder / "midiin")
    with ExitStack() as stack:
        midi = os.open(folder / "midiin", os.O_RDWR | os.O_NONBLOCK)
        stack.callback(os.close, midi)
        number = stack.enter_context((folder / "display").open("w"))
        xlog = stack.enter_context((folder / "xserver.log").open("w"))
        server = subprocess.Popen([args.xvfb, "-displayfd", str(number.fileno()), "-screen",
                                   "0", "900x700x24", "-nolisten", "tcp", "-noreset"],
                                  pass_fds=(number.fileno(),), stdout=xlog, stderr=xlog)
        stack.callback(stop, server)
        until(lambda: (folder / "display").read_text().strip(), "Xvfb did not start")
        display_name = ":" + (folder / "display").read_text().strip()
        env = dict(os.environ, DISPLAY=display_name, SDL_VIDEODRIVER="x11", SDL_AUDIODRIVER="dummy")
        log = stack.enter_context((folder / "hatari.log").open("w"))
        drive_options = []
        if args.sidecart_control:
            from sidecart import hatari_gate
            drive_options = hatari_gate.prepare(folder)
        emulator = subprocess.Popen([
            "hatari", "--machine", "st", "--memsize", "1", "--monitor", "rgb", "--tos",
            str(args.rom.resolve()), "--disk-a", str(disk), "--joy1", "keys", "--borders", "off",
            "--zoom", "1", "--statusbar", "off", "--cmd-fifo", "control", "--midi-out",
            str(folder / "out.bin"), "--midi-in", str(folder / "midiin"), "--sound", "off",
            "--confirm-quit", "off", "--fast-forward", "on", "--trace", "gemdos,midi",
            "--trace-file", "trace.log", *drive_options], cwd=folder, env=env, stdout=log, stderr=log)
        stack.callback(stop, emulator)
        until(lambda: (folder / "control").exists(), "Hatari did not start")
        time.sleep(2)
        conn = display.Display(display_name)
        stack.callback(conn.close)
        bench = Bench(folder, conn, midi)
        if args.transport_timing:
            from test_transport_timing import exercise
            exercise(bench, args.rom)
        elif args.soak_minutes:
            from test_studio_soak import exercise
            exercise(bench, args.rom, args.soak_minutes)
        elif args.identity:
            from test_identity_hatari import exercise
            exercise(bench,args.rom)
        elif args.sidecart_control:
            hatari_gate.exercise(bench,args.rom)
        elif args.mixer_input:
            bench.exercise_mixer_input(args.mixer_input == "trace")
        elif args.mixer_restart:
            bench.exercise_mixer_restart()
        elif args.burst:
            bench.exercise_midi_burst(args.burst)
        else:
            bench.exercise()
        if emulator.wait(timeout=10):
            raise RuntimeError("Hatari failed")
        if args.mixer_input == "trace":
            def read_capture(number):
                return json.loads(subprocess.check_output(["mtype", "-i", disk, f"::MIX{number:02}.JSN"]))
            first, second = read_capture(1), read_capture(2)
            assert all(doc["elapsed"] >= 3600 and doc["dropped_bytes"] == 0 and doc["text_base"] > 0
                       and len(bytes.fromhex(doc["tos_crash_area"])) == 108 for doc in (first, second))
            assert all(v is None for v in first["mixer"][0])
            assert second["mixer"][0][:4] == [127, 0, 64, 16]
            assert [row[0] for row in second["events"]] == sorted(row[0] for row in second["events"])
            assert {row[1] for row in second["events"]} == {"rx", "rq1", "input", "key"}
            assert any(bytes.fromhex(row[2])[6] & 8 for row in second["events"] if row[1] == "input")
            rx = b"".join(bytes.fromhex(r[2]) for r in second["events"] if r[1] == "rx")
            assert roland_data(32, [127, 0, 64, 16]) in rx
            print("PASS both JSON files read back from floppy with raw MIDI, requests, input samples and mixer state")
        if args.transport_timing or args.soak_minutes or args.identity or args.sidecart_control or args.burst or args.mixer_restart or args.mixer_input:
            return
        actual = subprocess.check_output(["mtype", "-i", disk, "::VSMIX.SYX"])
        assert actual == roland_data(32, range(16)) + roland_data(96, range(46, 62))
        smf = subprocess.check_output(["mtype", "-i", disk, "::SONG1.MID"])
        assert smf.startswith(b"MThd") and smf.endswith(bytes.fromhex("ff 2f 00"))
        assert bytes.fromhex("af 36 03") not in smf
        assert bytes.fromhex("ae 36 03") in smf and bytes.fromhex("af 21 02") in smf
        print("PASS malformed meter pairs excluded and keyboard pressure retained on disk")
        print("PASS files read back from emulated floppy")


if __name__ == "__main__":
    main()

