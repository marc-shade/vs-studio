"""Exercise the paired GUI programs over their real Hatari MIDI pipes."""

import argparse
import json
import math
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import wave
from contextlib import ExitStack
from pathlib import Path

from PIL import ImageGrab
from Xlib import X, display
from Xlib.ext import xtest

from test_studio_hatari import Bench, stop, until
from virtual_vs_midi import LEVEL, Recorder

ROOT = Path(__file__).resolve().parent


def verify_route_template(run):
    data = subprocess.check_output(["mtype", "-i", run / "studio.st", "::ROUTE1.SYX"])
    wire = [
        (r["direction"], bytes.fromhex(r["hex"]))
        for line in (run / "traffic.jsonl").read_text().splitlines()
        if (r := json.loads(line))["hex"].startswith("f0")
    ]
    pos = index = 0
    for row in range(32):
        count = 16 if row < 16 else 10
        bank, address = divmod(32 + 16 * row, 128)
        frame = data[pos : pos + 11 + count]
        assert frame[:9] == bytes([240, 65, 16, 0, 14, 18, 2, 7 + bank, address])
        assert (
            len(frame) == 11 + count
            and frame[-1] == 247
            and sum(frame[6:-1]) % 128 == 0
        )
        assert set(frame[9:-2]) <= {0, 1} and (row or frame[9] == 1)
        # Each row from the saved file must occur as an outgoing write and
        # an identical incoming read-back before the next row.
        index = wire.index(("RX", frame), index) + 1
        index = wire.index(("TX", frame), index) + 1
        pos += len(frame)
    assert pos == len(data)
    print("PASS all 416 saved routing switches match the recorder writes and replies")


def check_wire():
    replies = []
    recorder = Recorder(replies.append)
    # Device 17, request track 1 fader, split across two reads and a clock.
    request = bytes.fromhex("f0 41 10 00 0e 11 02 06 20 00 00 01 57 f7")
    recorder.feed(request[:6] + b"\xf8")
    assert not replies
    recorder.feed(request[6:])
    assert replies == [bytes.fromhex("f0 41 10 00 0e 12 02 06 20 64 74 f7")]
    replies.clear()
    for index, value in ((2, 17), (12, 0)):
        invalid = bytearray(request)
        invalid[index] = value
        recorder.feed(invalid)
    assert not replies
    recorder.feed(bytes.fromhex("b0 07 21 07 f8 22"))
    assert recorder.params[LEVEL] == 34
    recorder.feed(bytes.fromhex("f0 41 10 00 0e 12 02 06 20 00 00 f7"))
    assert recorder.params[LEVEL] == 34
    print(
        "PASS split packets, interleaved clock, running status, device and checksum filtering"
    )


def exercise(folder, conn, workflow, waveform_wav=None, remote=False):
    bench = Bench(folder, conn, None)
    bench.window.configure(x=16, y=110, stack_mode=X.Above)
    conn.sync()
    bench.control("hatari-option --fast-forward on")
    time.sleep(2)
    bench.point_at_program()
    if workflow == "sequence":
        bench.screenshot("launch-window")
    bench.control("hatari-event doubleclick")

    def traffic():
        return [
            json.loads(line)
            for line in (folder / "traffic.jsonl").read_text().splitlines()
            if line.endswith("}")
        ]

    def state():
        return json.loads((folder / "state.json").read_text())

    def check(label, predicate, timeout=15):
        try:
            until(predicate, label, timeout)
        except RuntimeError:
            bench.control("hatari-debug screenshot failed.png")
            raise
        print("PASS", label, flush=True)

    screenshot = bench.screenshot

    def session_notice(saved):
        # TOS logs Frename on entry. A mouse press during its floppy write
        # can finish before GEM resumes. Wait for the application's footer.
        # The Session page already labels "MIDI events" and "Session" in
        # the same ROM font as "MIDI session saved." and "Session loaded."
        frame = screenshot("disk-status")
        x, y, width = (5, 290, 32) if saved else (5, 72, 56)
        word = frame.crop((x, y, x + width, y + 16))
        footer = frame.crop((3, 380, 3 + width, 396))
        return len(word.getcolors()) == 2 and footer.tobytes() == word.tobytes()

    check("Atari requested initial mixer state", lambda: bool(traffic()))
    bench.control("hatari-option --fast-forward off")
    check(
        "initial mixer read reached the last bank",
        lambda: any(r["message"] == "Read 1 at 02 11 01" for r in traffic()),
    )

    def return_to_atari():
        bench.window.set_input_focus(X.RevertToParent, X.CurrentTime)
        conn.sync()
        for point in ((4, 4), (634, 195), (0, 0)):
            bench.move(*point)

    return_to_atari()
    bench.track_gem_pointer()
    click = bench.click
    if remote:
        from sidecart.control import exchange, STICK
        device = folder / "studio.link"
        until(lambda:(device/"output").is_fifo(),"Studio control endpoint")
        def send(action, *args):
            reply=exchange(device,action,args=args,link=True)
            if reply["result"]=="busy" and reply["page"]=="Audio" and reply["audio_waiting"]:
                until(lambda: not exchange(device,"info",link=True)["audio_waiting"],"audio reply",30)
                reply=exchange(device,action,args=args,link=True)
            assert reply["result"]=="ok", (action,args,reply)
            # The Atari publishes the acknowledgement before the next paint.
            time.sleep(.32)
        def click(x,y):
            send("click",x,y)
        def remote_key(key):
            scan={"0x01":27,"0x0b":48,"0x07":54,"0x05":52,"0x1c":13}
            send("key",scan[key] if key in scan else ord(key))
        def stick(key):
            index=STICK.index("fire" if key=="Control_R" else key.lower())
            send("joy",1<<index)
        bench.key=remote_key
        bench.joystick=stick


    if workflow in ("joystick", "joystick-reload"):
        disk_trace = folder / "gemdos.log"

        def save_completed(count):
            if disk_trace.read_text().count('Frename("JOYMAP.TMP", "JOYMAP.CFG")') != count:
                return False
            frame = screenshot("joystick-save")
            title = frame.crop((5, 56, 61, 72))
            return len(title.getcolors()) == 2 and title.tobytes() == frame.crop((3, 380, 59, 396)).tobytes()

        def settings():
            click(373, 5)
            click(415, 83)

        def exact(description, action, *packets):
            start = len(traffic())
            action()
            received = [r["hex"] for r in traffic()[start:] if r["direction"] == "RX"]
            assert received == list(packets), (description, received, packets)
            print("PASS", description, flush=True)

        def locate(slot):
            return f"f0 7f 10 06 44 02 00 {7+slot:02x} f7"

        def check_custom():
            for direction, slot in (("Up", 8), ("Down", 2), ("Left", 3), ("Right", 4)):
                exact(f"{direction} recalls locator {slot}", lambda: bench.joystick(direction), locate(slot))
            exact("Fire is disabled", lambda: bench.joystick("Control_R"))
            exact("right mouse uses the same disabled binding",
                  lambda: (bench.button(True, 3), bench.button(False, 3)))
            exact("left mouse still plays", lambda: click(194, 17), "f0 7f 10 06 03 f7")
            check("recorder counter runs after mouse Play", lambda: state()["mode"] == "Playing")
            exact("left mouse still stops", lambda: click(248, 17), "f0 7f 10 06 01 f7")

        if workflow == "joystick":
            settings()
            click(379, 30)  # Transport preset
            click(40, 156)
            click(215, 5)  # Arrange page, pointer away from the transport
            for direction, command in (("Up", 3), ("Down", 1), ("Right", 4), ("Left", 5)):
                exact(f"transport preset {direction}", lambda: bench.joystick(direction),
                      f"f0 7f 10 06 {command:02x} f7")
            click(248, 17)
            settings()
            click(265, 30)  # Mixer preset
            click(40, 156)
            level, pan = (state()["tracks"][0][field] for field in ("level", "pan"))
            bench.joystick("Down")
            check("Session-page joystick trims selected track level",
                  lambda: state()["tracks"][0]["level"] == level - 1)
            bench.joystick("Right")
            check("Session-page joystick pans selected track",
                  lambda: state()["tracks"][0]["pan"] == pan + 1)
            settings()
            click(488, 30)  # Locators preset
            click(155, 155)  # Persist the preset before making custom edits
            until(lambda: save_completed(1), "no preset save")
            exact("stick selects a binding without transmitting", lambda: bench.joystick("Up"))
            click(520, 169)  # Locator 8
            exact("Fire selects its own binding in settings", lambda: bench.joystick("Control_R"))
            click(520, 71)  # Record (confirm)
            click(40, 156)
            exact("assigned Fire opens Record confirmation without transmitting",
                  lambda: bench.joystick("Control_R"))
            assert screenshot("joystick-record-prompt").getpixel((527, 376)) == (0, 170, 136)
            exact("declining joystick Record leaves the recorder stopped", lambda: bench.key("n"))
            assert state()["mode"] == "Stopped"
            settings()
            click(321, 49)  # Off
            bench.move(272, 145)
            screenshot("joystick-settings")
            click(155, 155)
            until(lambda: save_completed(2), "no custom map save")
            click(40, 156)
        check_custom()
        bench.key("q")
        check("controller exited to GEM", lambda: "Pterm(0)" in disk_trace.read_text())
        bench.control("hatari-shortcut quit")
        return

    if workflow == "names":
        click(549, 5)
        check("name returned on opening Audio",
              lambda: any(r["message"] == "Remote response 45" for r in traffic()))

        def field_open():
            return screenshot("rename-field").getpixel((498, 324)) == (0, 170, 136)

        def name_ready():
            frame = screenshot("rename-ready")
            return (frame.getpixel((618, 84)) == (0, 170, 136)
                    and frame.getpixel((498, 324)) != (0, 170, 136))

        check("Atari ready for name entry", name_ready)
        for fast in (False, True):
            if fast:
                # Park the pointer over Rename for each subsequent physical press.
                click(236, 46)
                check("Rename selected", field_open)
                bench.key("0x01")
                check("Escape closed name entry", name_ready)
            for name in ("take", "tape", "time", "tone"):
                if fast:
                    if remote:
                        send("hold", 236, 46)
                    else:
                        xtest.fake_input(conn, X.ButtonPress, 1)
                        conn.sync()
                        time.sleep(.035)
                    bench.key(name[0])
                    if not remote:
                        bench.button(False)
                else:
                    click(236, 46)
                check("name field displayed", field_open)
                for index, letter in enumerate(name):
                    if index or not fast:
                        bench.key(letter)
                    x = 65 + index * 8
                    check(f"character {index + 1} displayed", lambda: len(
                        screenshot("rename-text").crop((x, 84, x + 8, 100)).getcolors()
                    ) == 2)
                first = len(traffic())
                if fast:
                    bench.key("0x1c")
                else:
                    click(465, 164)
                def name_returned():
                    messages = [(r["message"], bytes.fromhex(r["hex"])[12:28].rstrip())
                                for r in traffic()[first:]
                                if r["message"] in ("Remote command 0d", "Remote response 45")]
                    return messages == [("Remote command 0d", name.encode()),
                                        ("Remote response 45", name.encode())]
                check(f"recorder received and returned {name}", name_returned)
                check("Atari completed rename", name_ready)
        bench.key("q")
        bench.control("hatari-shortcut quit")
        return

    if waveform_wav is not None:
        # At the initial 0..1024 block range each of the 64 columns covers
        # 256 samples. Compute the reference from the source file independently.
        peaks = []
        with wave.open(str(waveform_wav), "rb") as source:
            assert source.getsampwidth() == 2
            for _ in range(64):
                block = source.readframes(256)
                samples = struct.unpack(f"<{len(block) // 2}h", block)[
                    :: source.getnchannels()
                ]
                amplitude = max(map(abs, samples), default=0)
                peaks.append(
                    max(0, round(127 + 20 * math.log10(amplitude / 32768)))
                    if amplitude
                    else 0
                )
        click(549, 5)
        check(
            "recorder identified the source V-Track",
            lambda: any(r["message"] == "Remote response 45" for r in traffic()),
        )
        check(
            "Audio is ready",
            lambda: screenshot("wave-ready").getpixel((618, 84)) == (0, 170, 136),
        )
        click(466, 45)

        def measured():
            packets = {}
            for row in traffic():
                if row["message"] == "Remote response 43":
                    frame = bytes.fromhex(row["hex"])
                    if frame[10:12] == bytes(2) and sum(frame[6:-1]) % 128 == 0:
                        packets[tuple(frame[12:14])] = frame[14:-2]
            return packets == {(0, 0): bytes(peaks[:32]), (0, 1): bytes(peaks[32:])}

        check("all 64 measured peaks match the supplied WAV", measured)

        def rendered():
            frame = screenshot("wav-profile")
            for col, peak in enumerate(peaks):
                height = peak * 25 // 127
                for y in range(80, 131):
                    active = frame.getpixel((12 + 9 * col, y * 2)) == (0, 170, 136)
                    if active != (abs(y - 105) <= height):
                        return False
            return True

        check("every displayed waveform column matches the source WAV", rendered)
        bench.key("q")
        bench.control("hatari-shortcut quit")
        return

    def audio_checks():
        # Select a fresh track bank so the Audio page opens on track 1, V-Track 1.
        click(50, 181)
        click(549, 5)
        check(
            "Audio page reads V-Track name",
            lambda: any(
                row["hex"].startswith("f0 41 10 00 0e 12 05 00 00 45 00 00")
                for row in traffic()
            ),
        )
        click(170, 30)  # Track 2 contains the half-scale PCM fixture.
        click(309, 46)
        check(
            "source track has one PCM event",
            lambda: any(
                row["hex"].startswith(
                    "f0 41 10 00 0e 12 05 00 00 48 00 10 00 00 01 00 00 01 00 00 01"
                )
                for row in traffic()
            ),
        )

        def audio_ready():
            check(
                "audio controls available",
                lambda: screenshot("audio-ready").getpixel((618, 84)) == (0, 170, 136),
            )

        def read_wave(label, level, target=None):
            audio_ready()
            first = len(traffic())
            click(466, 45)

            def completed_wave():
                indices = set()
                for row in traffic()[first:]:
                    if row["message"] != "Remote response 43":
                        continue
                    packet = bytes.fromhex(row["hex"])
                    if target is not None and packet[10:12] != bytes(
                        [target >> 7, target & 127]
                    ):
                        continue
                    if (
                        packet[14:-2] == bytes([level]) * 32
                        and sum(packet[6:-1]) % 128 == 0
                    ):
                        indices.add(tuple(packet[12:14]))
                return {(0, 0), (0, 1)} <= indices

            check(
                label,
                completed_wave,
            )
            audio_ready()
            if level:
                check(
                    "SC1224 waveform shows PCM envelope",
                    lambda: (
                        screenshot("audio-wave").getpixel((14, 2 * 85)) == (0, 170, 136)
                    ),
                )

        read_wave("wave reply carries measured half-scale PCM", 121, 16)
        # Copy first 1024 blocks to another V-Track starting at block zero.
        click(617, 65)  # To block number
        bench.key("0x0b")
        click(465, 164)
        click(560, 30)  # Destination track 1, V-Track 2

        def edit(label, x, command):
            audio_ready()
            click(x, 146)
            first = len(traffic())
            click(38, 165)
            assert all(
                r["message"] != f"Remote command {command:02x}"
                for r in traffic()[first:]
            )
            click(548, 193)
            check(
                label,
                lambda: (
                    any(
                        r["message"] == f"Remote command {command:02x}"
                        for r in traffic()[first:]
                    )
                    and any(
                        r["message"] == "Remote response 40" for r in traffic()[first:]
                    )
                ),
            )

            # The virtual VS writes its wire log before the Atari can service
            # the incoming acknowledgement. Wait for the native confirmation
            # in the footer. Both strings begin with the transport label Record.
            def gui_confirmed():
                frame = screenshot("edit-confirmed")
                label = frame.crop((284, 26, 332, 42))
                footer = frame.crop((3, 380, 51, 396))
                confirmed_c = frame.crop((75, 380, 83, 396))
                return (
                    label.tobytes() == footer.tobytes()
                    and label.crop((16, 0, 24, 16)).tobytes() == confirmed_c.tobytes()
                    and frame.getpixel((618, 84)) == (0, 170, 136)
                )

            check(label + " on Atari screen", gui_confirmed)

        edit("copy confirmed by recorder", 30, 0x14)
        click(147, 30)  # Source back to track 1
        click(272, 30)  # V-Track 2
        read_wave("copied V-Track returns the same PCM", 121, 1)
        edit("erase confirmed by recorder", 343, 0x19)
        read_wave("erased V-Track returns silence", 0)
        edit("undo confirmed by recorder", 500, 2)
        read_wave("undo restores measured audio", 121)
        click(236, 46)
        for letter in "take":
            bench.key(letter)
        click(465, 164)
        audio_ready()
        click(27, 46)
        check(
            "track name round-trips through the recorder",
            lambda: any(
                r["message"] == "Remote response 45"
                and bytes.fromhex(r["hex"])[12:28].rstrip() == b"take"
                for r in traffic()
            ),
        )

        edit("insert opens space on the selected V-Track", 180, 0x17)
        read_wave("inserted range returns silence", 0)
        edit("cut closes the gap on the selected V-Track", 265, 0x18)
        read_wave("cut brings the original PCM back to block zero", 121)
        click(560, 30)  # Dest now V3, source V2
        edit("move transfers the region to V3", 110, 0x15)
        read_wave("move clears original source", 0)
        click(272, 30)
        read_wave("move retains destination waveform", 121)
        click(536, 30)  # Destination back to V2
        edit("swap exchanges source and destination takes", 426, 0x16)
        read_wave("swap exchanges the source audio", 0)
        edit("undo reverses V-Track exchange", 500, 2)
        read_wave("undo exchange restores source", 121)
        edit("redo reapplies V-Track exchange", 574, 3)
        read_wave("redone exchange clears source", 0)
        # The full transport workflow can leave track 1 armed. The standalone
        # audio workflow begins in Play. Arm exactly once when needed.
        click(50, 181)
        if state()["tracks"][0]["status"] != "Armed":
            click(20, 45)
        check("routed recording destination is armed", lambda: state()["tracks"][0]["status"] == "Armed")
        click(462, 5)
        def active_take_visible():
            frame=screenshot("take-before-record")
            return any(frame.getpixel((140+31*i,132))==(0,170,136) for i in range(16))
        check("active take is visible before switching",active_take_visible)
        click(239, 65)  # First track, fourth V-Track
        click(287, 34)
        check(
            "fourth V-Track active for recording",
            lambda: state()["tracks"][0]["take"] == 4,
        )
        click(579, 181)
        click(312, 31)  # Input sources
        click(405, 31)
        check(
            "input routing read before recording",
            lambda: any(r["message"] == "Read 10 at 02 09 20" for r in traffic()),
        )
        first = len(traffic())
        click(103, 78)  # Input 2 to recording bus 1
        check(
            "input 2 routed to bus 1",
            lambda: any(
                r["direction"] == "RX"
                and r["hex"].startswith("f0 41 10 00 0e 12 02 09 21 01")
                for r in traffic()[first:]
            ),
        )
        click(28, 17)
        click(315, 17)
        click(545, 193)
        check(
            "recording routed PCM on track 1",
            lambda: state()["mode"] == "Recording" and state()["seconds"] >= 0.3,
        )
        click(365, 17)
        click(250, 17)
        check("routed take stopped", lambda: state()["mode"] == "Stopped")
        click(50, 181)
        click(549, 5)
        for selected in range(1, 4):
            audio_ready()
            first = len(traffic())
            click(272, 30)
            check(
                f"source selector advances to V-Track {selected + 1}",
                lambda: any(
                    r["message"] == "Remote response 45"
                    and bytes.fromhex(r["hex"])[10:12] == bytes([0, selected])
                    for r in traffic()[first:]
                ),
            )
        audio_ready()
        click(408, 65)  # End marker block number
        bench.key("0x07")
        bench.key("0x05")
        click(465, 164)
        read_wave("newly recorded V-Track contains the routed half-scale PCM", 121, 3)

    if workflow == "effects":
        click(465, 181)
        click(291, 31)
        check(
            "FX1 algorithm header read",
            lambda: any(
                r["direction"] == "TX"
                and r["hex"].startswith("f0 41 10 00 0e 12 04 00 00 00 00")
                for r in traffic()
            ),
        )
        for _ in range(35):
            click(389, 31)
        first = len(traffic())
        click(520, 31)
        assert not any("algorithm 35" in r["message"] for r in traffic()[first:])
        click(545, 193)
        check(
            "Mastering Tool Kit selected on FX1",
            lambda: any(r["message"] == "FX 1 algorithm 35" for r in traffic()[first:]),
        )
        # Six two-byte switches precede the first pair of packed controls.
        for _ in range(6):
            click(63, 162)
        click(319, 162)
        first_packet = "f0 41 10 00 0e 12 04 00 1a 7f 00"
        check(
            "negative mastering input gain encoded in one byte",
            lambda: any(
                r["direction"] == "TX" and r["hex"].startswith(first_packet)
                for r in traffic()[first:]
            ),
        )
        click(63, 162)
        click(370, 162)
        check(
            "editing low EQ type preserves the adjacent signed gain",
            lambda: any(
                r["direction"] == "TX"
                and r["hex"].startswith("f0 41 10 00 0e 12 04 00 1a 7f 01")
                for r in traffic()[first:]
            ),
        )
        bench.key("q")
        bench.control("hatari-shortcut quit")
        return

    if workflow == "sequence":
        click(216, 4)  # Arrange track bank 9-16
        click(127, 40)
        click(89, 66)  # Track 9, first bar
        click(363, 40)  # Velocity 97
        click(509, 40)
        click(509, 40)  # Gate 7, crosses into next bar
        click(608, 40)  # One octave up
        click(601, 164)  # Sixteenth 16, pitch 72
        click(216, 4)
        click(343, 40)  # Copy bar containing the onset
        click(220, 67)  # Bar 3
        click(216, 4)
        click(433, 40)
        click(153, 67)  # Bar 2 contains the original note release
        click(216, 4)
        click(340, 40)
        click(295, 67)  # Bar 4
        click(216, 4)
        click(433, 40)
        click(365, 4)
        click(165, 61)  # Tempo 121
        click(227, 41)
        check("cross-bar sequence saved", lambda: session_notice(saved=True))
        click(170, 41)  # Slot 2 contains an end-of-track event with an invalid length.
        click(302, 41)
        disk_trace = folder / "gemdos.log"
        check(
            "Atari opened the damaged session",
            lambda: 'Fopen("SONG2.MID", read-only)' in disk_trace.read_text(),
        )
        click(170, 41)
        click(227, 41)
        check(
            "current arrangement saved after rejected load",
            lambda: 'Frename("SONG3.TMP", "SONG3.MID")' in disk_trace.read_text()
            and session_notice(saved=True),
        )
        click(165, 61)
        click(227, 41)
        check(
            "saving over an existing session retains the previous arrangement",
            lambda: 'Frename("SONG3.MID", "SONG3.BAK")' in disk_trace.read_text()
            and session_notice(saved=True),
        )
        bench.track_gem_pointer()
        bench.key("q")
        check(
            "Atari returned to GEM after the backup and final rename",
            lambda: "Pterm(0)" in disk_trace.read_text(),
        )
        bench.control("hatari-shortcut quit")
        return

    if workflow == "audio":
        audio_checks()
        bench.key("q")
        bench.control("hatari-shortcut quit")
        return

    for mode in ("Forward", "Rewind"):
        click(138, 17)
        check(
            "mouse fast-forward advances the counter",
            lambda: state()["mode"] == "Forward" and state()["seconds"] > 8,
        )
        if mode == "Rewind":
            click(84, 17)
            check("mouse rewind enters reverse", lambda: state()["mode"] == "Rewind")
            rewinding_from = state()["seconds"]
            check(
                "rewind moves the counter backwards",
                lambda: state()["seconds"] < rewinding_from,
            )
        offset = len(traffic())
        click(28, 17)
        check(
            "recorder receives Zero during " + mode,
            lambda: any(r["message"] == "Locate time" for r in traffic()[offset:]),
        )
        rx = [r["hex"] for r in traffic()[offset:] if r["direction"] == "RX"]
        assert rx == ["f0 7f 10 06 01 f7", "f0 7f 10 06 44 06 01 00 00 00 00 00 f7"], rx
        time.sleep(0.35)
        observed = state()
        assert observed["mode"] == "Stopped" and observed["seconds"] == 0, observed
        print("PASS Zero stops " + mode + " and holds the recorder at zero", flush=True)

    click(190, 17)
    check(
        "mouse Play advances virtual recorder",
        lambda: state()["mode"] == "Playing" and state()["seconds"] > 0.3,
    )
    timing = "mtc_pieces" if state()["sync"] == "MTC" else "clock_pulses"
    check("virtual recorder sends " + timing, lambda: state()[timing] >= 8)
    count = len(traffic())
    click(190, 17)
    check(
        "Play can be sent again while local timeline runs",
        lambda: any(r["hex"] == "f0 7f 10 06 03 f7" for r in traffic()[count:]),
    )
    count = len(traffic())
    click(20, 45)
    check(
        "recorder declines Play-to-Arm during playback",
        lambda: (
            any(
                r["message"] == "Track status change declined"
                for r in traffic()[count:]
            )
            and state()["tracks"][0]["status"] == "Play"
        ),
    )
    # Move off the buttons before reading their fill colors.
    bench.move(30, 70)
    pixels = screenshot("arm-during-play")
    assert pixels.getpixel((5, 82)) == (0, 0, 34), "Atari indicated Arm after VS declined"
    # Compare the visible status word to the same ROM glyphs on transport Play.
    status_bg = pixels.getpixel((3, 110))
    play_bg = pixels.getpixel((170, 26))
    status_glyphs = [pixels.getpixel((5+x, 110+y)) != status_bg for y in range(16) for x in range(32)]
    play_glyphs = [pixels.getpixel((172+x, 26+y)) != play_bg for y in range(16) for x in range(32)]
    assert any(play_glyphs) and status_glyphs == play_glyphs
    assert any(
        r["hex"] == "f0 41 10 00 0e 12 02 00 00 01 7d f7" for r in traffic()[count:]
    )
    print("PASS Atari shows confirmed playback status after rejected arm", flush=True)
    count = len(traffic())
    click(60, 45)
    check(
        "recorder accepts mute during playback",
        lambda: state()["tracks"][0]["status"] == "Muted",
    )
    bench.move(35, 70)
    assert screenshot("mute-during-play").getpixel((42, 82)) == (238, 102, 0)
    assert any(
        r["hex"] == "f0 41 10 00 0e 12 02 00 00 41 3d f7" for r in traffic()[count:]
    )
    print("PASS Atari shows confirmed mute while playing", flush=True)
    click(250, 17)
    check("mouse Stop stops recorder", lambda: state()["mode"] == "Stopped")
    position = state()["seconds"]
    time.sleep(0.3)
    assert state()["seconds"] == position
    # The footer begins with "Stop sent." in both modes. The second "Stop"
    # is drawn only when the Atari receives the recorder's FC timing byte.
    footer = screenshot("stop-feedback").crop((3, 380, 243, 396))
    first_word = footer.crop((0, 0, 32, 16))
    assert len(first_word.getcolors()) == 2
    if state()["sync"] == "Clock":
        assert any(row["hex"] == "fc" and row["direction"] == "TX" for row in traffic())
        assert footer.crop((128, 0, 160, 16)).tobytes() == first_word.tobytes()
        print(
            "PASS Atari displays incoming MIDI Stop after sending MMC Stop", flush=True
        )
    else:
        assert all(row["hex"] != "fc" for row in traffic())
        assert len(footer.crop((88, 0, 240, 16)).getcolors()) == 1
        print("PASS MTC-only stop displays the outgoing command alone", flush=True)

    click(365, 4)
    offset = len(traffic())
    click(438, 136)  # Store 8
    assert state()["locators"] == [None] * 8
    assert not any(r["direction"] == "RX" for r in traffic()[offset:])
    click(545, 192)
    check(
        "confirmed Store 8 captures recorder position",
        lambda: state()["locators"] == [None] * 7 + [position],
    )
    assert any(r["hex"] == "f0 7f 10 06 4c 02 0f 01 f7" for r in traffic()[offset:])
    click(28, 17)
    check("position is zero before locator recall", lambda: state()["seconds"] == 0)
    offset = len(traffic())
    click(438, 136)
    click(607, 192)  # No
    assert not any(r["direction"] == "RX" for r in traffic()[offset:])
    assert state()["locators"][7] == position
    print("PASS cancelling Store 8 preserves the saved position", flush=True)
    click(438, 123)  # Recall 8
    check(
        "Recall 8 restores saved nonzero position",
        lambda: state()["mode"] == "Stopped" and state()["seconds"] == position,
    )
    assert any(r["hex"] == "f0 7f 10 06 44 02 00 0f f7" for r in traffic()[offset:])
    click(50, 181)
    click(60, 45)
    check("Mute toggles the muted track back to Play", lambda: state()["tracks"][0]["status"] == "Play")
    click(20, 45)
    check("one Arm click arms the track", lambda: state()["tracks"][0]["status"] == "Armed")
    bench.move(35, 70)
    assert screenshot("arm-toggle-on").getpixel((5, 82)) == (238, 102, 0)
    click(20, 45)
    check("the same Arm button returns the track to Play", lambda: state()["tracks"][0]["status"] == "Play")
    bench.move(35, 70)
    assert screenshot("arm-toggle-off").getpixel((5, 82)) == (0, 0, 34)
    click(20, 45)
    check(
        "strip Arm changes recorder track 1",
        lambda: state()["tracks"][0]["status"] == "Armed",
    )
    count = len(traffic())
    click(315, 17)
    assert not any(r["hex"] == "f0 7f 10 06 06 f7" for r in traffic()[count:])
    click(545, 192)
    check(
        "confirmed mouse Record starts recording mode",
        lambda: state()["mode"] == "Recording",
    )
    click(365, 17)
    check("Punch Out returns to Play", lambda: state()["mode"] == "Playing")
    click(250, 17)
    check("stopped after punch out", lambda: state()["mode"] == "Stopped")
    for y, level in ((133, 0), (70, 127)):
        click(23, y)
        check(
            f"fader sets track 1 to {level}",
            lambda: state()["tracks"][0]["level"] == level,
        )
    bench.joystick("Right")
    bench.joystick("Up")
    check(
        "joystick trims track 2 from its returned value",
        lambda: state()["tracks"][1]["level"] == 101,
    )
    click(462, 5)
    time.sleep(1)
    pixels = screenshot("take-read")
    assert all(pixels.getpixel((145, 132 + 28 * i)) == (0, 170, 136) for i in range(8))
    print("PASS returned active takes displayed on the Atari", flush=True)
    click(209, 65)
    click(287, 34)
    check(
        "V-Track write reaches virtual recorder",
        lambda: state()["tracks"][0]["take"] == 3,
    )
    check(
        "Atari highlights confirmed take 3",
        lambda: screenshot("take-confirmed").getpixel((208, 132)) == (0, 170, 136),
    )

    click(579, 182)
    click(405, 32)
    time.sleep(0.6)
    click(27, 77)
    check(
        "routing switch read after write",
        lambda: any(
            r["direction"] == "TX"
            and r["hex"].startswith("f0 41 10 00 0e 12 02 07 20 01")
            for r in traffic()
        ),
    )
    click(230, 148)
    check(
        "Atari captures the recording-bus routing template",
        lambda: (
            'Frename("ROUTE1.TMP", "ROUTE1.SYX")' in (folder / "gemdos.log").read_text()
        ),
        75,
    )
    first = len(traffic())
    click(27, 77)
    check(
        "routing switch changed after capture",
        lambda: any(
            r["direction"] == "RX"
            and r["hex"].startswith("f0 41 10 00 0e 12 02 07 20 00")
            for r in traffic()[first:]
        ),
    )
    first = len(traffic())
    click(353, 148)
    assert not any(r["message"].startswith("Write") for r in traffic()[first:])
    click(545, 193)
    check(
        "Atari restores track and input routing across all 16 buses",
        lambda: (
            sum(r["message"].startswith("Write ") for r in traffic()[first:]) == 32
            and any(r["message"] == "Read 10 at 02 0b 10" for r in traffic()[first:])
        ),
        75,
    )
    assert any(
        r["direction"] == "TX" and r["hex"].startswith("f0 41 10 00 0e 12 02 07 20 01")
        for r in traffic()[first:]
    )
    click(363, 181)  # EQ / AUX
    click(530, 31)  # Show inputs, retaining strip 2
    check(
        "input EQ bank read reached the last input send",
        lambda: any(r["message"] == "Read 10 at 02 0e 70" for r in traffic()),
    )
    first = len(traffic())
    click(253, 49)  # Input 2 low frequency
    check(
        "input 2 low EQ uses its documented input controller",
        lambda: any(r["hex"] == "b1 47 7b" for r in traffic()[first:]),
    )
    click(338, 31)
    check(
        "input 2 EQ switch is read back",
        lambda: any(
            r["hex"].startswith("f0 41 10 00 0e 12 02 01 31 01")
            and r["direction"] == "TX"
            for r in traffic()[first:]
        ),
    )
    click(468, 181)
    click(210, 31)  # FX2, initialized as a Delay unit.
    click(292, 31)
    time.sleep(0.8)
    assert screenshot("effect-read").getpixel((391, 276)) == (0, 170, 136)
    print("PASS Atari displays FX2 return level from recorder", flush=True)
    click(380, 162)
    check(
        "Delay switch read back on FX2",
        lambda: any(
            r["direction"] == "TX"
            and r["hex"].startswith("f0 41 10 00 0e 12 04 01 0e 00 01")
            for r in traffic()
        ),
    )
    click(389, 31)  # Stage the next algorithm, Stereo Delay Chorus.
    first = len(traffic())
    click(524, 31)
    assert not any(r["message"] == "FX 2 algorithm 2" for r in traffic()[first:])
    click(545, 193)
    check(
        "confirmed FX algorithm resets and reloads its parameter header",
        lambda: (
            any(r["message"] == "FX 2 algorithm 2" for r in traffic()[first:])
            and any(
                r["direction"] == "TX"
                and r["hex"].startswith("f0 41 10 00 0e 12 04 01 00 00 02")
                for r in traffic()[first:]
            )
        ),
    )
    click(82, 96)
    click(82, 96)
    click(250, 96)
    check(
        "preset bank 2 program 0 reaches FX2",
        lambda: any(r["message"] == "FX 2   bank 2   program 0" for r in traffic()),
    )

    click(365, 4)
    click(225, 101)
    check(
        "VS-1680 identity returned to Session",
        lambda: any(r["message"] == "VS-1680 identity" for r in traffic()),
    )
    click(232, 145)
    check(
        "mix snapshot requested both parts",
        lambda: any(
            r["hex"].startswith("f0 41 10 00 0e 11 02 06 60")
            for r in traffic()[
                next(
                    i
                    for i, r in enumerate(traffic())
                    if r["message"] == "VS-1680 identity"
                ) :
            ]
        ),
    )
    check(
        "Atari commits snapshot to disk",
        lambda: (
            'Frename("VSMIX.TMP", "VSMIX.SYX")' in (folder / "gemdos.log").read_text()
        ),
    )
    # Exercise the sequencer against timing and note traffic from this pair.
    click(287, 4)
    click(56, 165)
    click(365, 4)
    if state()["sync"] == "Clock":
        click(76, 82)
    click(30, 16)
    count = len(traffic())
    click(190, 17)
    check(
        "sequencer note-on and release reach the recorder",
        lambda: {"90 3c 60", "80 3c 00"} <= {r["hex"] for r in traffic()[count:]},
    )
    click(250, 17)
    check("sequencer playback stopped", lambda: state()["mode"] == "Stopped")
    click(227, 41)
    check(
        "Atari commits MIDI session to disk",
        lambda: (
            'Frename("SONG1.TMP", "SONG1.MID")' in (folder / "gemdos.log").read_text()
        ),
    )
    check(
        "slot 1 save completed on the Atari display", lambda: session_notice(saved=True)
    )
    click(50, 181)
    time.sleep(0.5)
    # Move the recorder's own track 3 fader. The Atari must display the
    # returned CC and must not echo it back to the recorder.
    panel = next(
        w
        for w in conn.screen().root.query_tree().children
        if w.get_wm_name() == "Virtual VS-1680"
    )
    content = panel.query_tree().children[0]
    canvas = next(
        w
        for w in content.query_tree().children
        if w.get_geometry().height >= 150 and not w.query_tree().children
    )
    geometry = canvas.get_geometry()

    def panel_fader(y):
        point = bench.root.translate_coords(canvas, geometry.width * 5 // 16, y)
        xtest.fake_input(conn, X.MotionNotify, root=bench.root, x=point.x, y=point.y)
        conn.sync()
        bench.button(True)
        bench.button(False)

    count = len(traffic())
    panel_fader(45)
    check(
        "virtual panel sends track 3 fader to Atari",
        lambda: any(
            r["direction"] == "TX" and r["hex"] == "b2 07 7f" for r in traffic()[count:]
        ),
    )
    pixels = screenshot("panel-fader")
    assert pixels.getpixel((178, 142)) == (0, 170, 136)
    assert not any(
        r["direction"] == "RX" and r["hex"] == "b2 07 7f" for r in traffic()[count:]
    )
    print("PASS Atari displayed recorder fader at maximum without echo", flush=True)
    screenshot("tracks")
    ImageGrab.grab(bbox=(0, 0, 1600, 700), xdisplay=conn.get_display_name()).save(
        folder / "bench.png"
    )

    # Overdub movements made on the recorder into slot 2. Slot 1 holds
    # the note-only arrangement made before this automation pass.
    return_to_atari()
    click(365, 4)
    click(170, 40)
    click(245, 82)
    bench.key("z")
    bench.key("p")
    check(
        "transport is running for fader capture", lambda: state()["mode"] == "Playing"
    )
    count = len(traffic())
    panel_fader(geometry.height - 46)
    panel_fader(45)
    bench.key("s")
    check("transport stopped after fader capture", lambda: state()["mode"] == "Stopped")

    def fader_values(direction):
        return [
            row["hex"]
            for row in traffic()[count:]
            if row["direction"] == direction and row["hex"].startswith("b2 07 ")
        ]

    endpoints = ["b2 07 00", "b2 07 7f"]
    assert fader_values("TX") == endpoints and not fader_values("RX")
    print("PASS two recorder fader moves captured on the wire without echo", flush=True)
    return_to_atari()
    click(245, 82)
    click(227, 41)
    disk_trace = folder / "gemdos.log"
    check(
        "automation take committed to slot 2",
        lambda: 'Frename("SONG2.TMP", "SONG2.MID")' in disk_trace.read_text(),
    )
    check(
        "slot 2 save completed on the Atari display", lambda: session_notice(saved=True)
    )
    # Replace the live take with slot 1, then load it back from slot 2.
    for slot, x in ((1, 140), (2, 170)):
        click(x, 40)
        offset = len(disk_trace.read_text())
        click(302, 40)

        def loaded():
            trace = disk_trace.read_text()[offset:]
            return (
                f'Fopen("SONG{slot}.MID", read-only)' in trace
                and "Fread(" in trace
                and "Fclose(" in trace
            )

        check(f"Atari loaded slot {slot} from disk", loaded)
        check(
            f"slot {slot} load completed on the Atari display",
            lambda: session_notice(saved=False),
        )
    click(50, 181)
    click(183, 101)
    check(
        "track 3 set to an intermediate level before playback",
        lambda: 0 < state()["tracks"][2]["level"] < 127,
    )
    bench.key("z")
    count = len(traffic())
    bench.key("p")
    check(
        "reloaded automation moves virtual track 3 down then up",
        lambda: (
            fader_values("RX") == endpoints and state()["tracks"][2]["level"] == 127
        ),
    )
    bench.key("s")
    assert not fader_values("TX")
    click(365, 4)
    click(170, 40)  # Save this pass separately so the original take can be compared.
    click(245, 82)
    check(
        "MIDI capture enabled for the meter pass",
        lambda: screenshot("capture-meters").getpixel((354, 2 * 81)) == (0, 170, 136),
    )
    click(480, 149)
    check(
        "Atari enables VS level meter transmission", lambda: state()["meters_enabled"]
    )
    click(50, 181)
    bench.key("z")
    meter_start = len(traffic())
    bench.key("p")
    check(
        "virtual tracks measure half and full scale from PCM",
        lambda: [track["meter"] for track in state()["tracks"][1:3]] == [37, 54],
    )

    def displayed_peaks():
        frame = screenshot("wav-meters")
        return (
            frame.getpixel((155, 2 * 96)) == (0, 170, 136)
            and frame.getpixel((155, 2 * 95)) != (0, 170, 136)
            and frame.getpixel((235, 2 * 79)) == (238, 102, 0)
        )

    check(
        "Atari meters display -6 dB and full scale from the virtual WAV",
        displayed_peaks,
    )
    check(
        "end of WAV clears both readings during playback",
        lambda: (
            state()["mode"] == "Playing"
            and state()["seconds"] >= 3
            and all(track["meter"] == 0 for track in state()["tracks"])
        ),
    )

    def meters_cleared():
        frame = screenshot("wav-ended")
        return frame.getpixel((155, 264)) == frame.getpixel((235, 264)) == (0, 0, 34)

    check("Atari meters return to silence", meters_cleared)
    bench.key("s")
    assert not any(
        row["direction"] == "RX" and row["hex"].startswith("af ")
        for row in traffic()[meter_start:]
    )
    print("PASS no meter messages echoed back during capture", flush=True)
    click(365, 4)
    click(245, 82)
    click(227, 41)
    check(
        "meter pass committed to slot 3",
        lambda: 'Frename("SONG3.TMP", "SONG3.MID")' in disk_trace.read_text(),
    )
    check(
        "slot 3 save completed on the Atari display", lambda: session_notice(saved=True)
    )
    audio_checks()
    bench.key("q")
    bench.control("hatari-shortcut quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rom", required=True, type=Path)
    parser.add_argument("--xvfb", default="Xvfb")
    parser.add_argument("--sidecart-control", action="store_true",
                        help="drive Studio clicks, keys and joystick over the serial bridge")
    parser.add_argument("--sync", choices=["Clock", "MTC"], default="Clock")
    parser.add_argument("--disk", type=Path, default=ROOT / "VSTUDIO.ST")
    workflows = parser.add_mutually_exclusive_group()
    workflows.add_argument(
        "--workflow", choices=("all", "audio", "sequence", "effects", "names", "joystick", "joystick-reload"), default="all"
    )
    workflows.add_argument(
        "--waveform-wav",
        type=Path,
        help="check channel 1 of a 16-bit PCM WAV against the Atari waveform",
    )
    args = parser.parse_args()
    check_wire()
    folder = Path(tempfile.mkdtemp(prefix="vs-paired-test-"))
    print("Evidence", folder, flush=True)
    run = folder / "run"
    disk = args.disk.resolve()
    if args.workflow == "sequence":
        disk = Path(shutil.copyfile(disk, folder / "disk-recovery.st"))
        # One valid note, followed by an end-of-track meta event with an invalid
        # payload. The decoder has already consumed music when it reaches the error.
        damaged = folder / "SONG2.MID"
        damaged.write_bytes(
            bytes.fromhex(
                "4d546864 00000006 0000 0001 0018 4d54726b 00000009 00 90 40 7f 60 ff 2f 01 00"
            )
        )
        # Reuse a directory entry on this private fixture disk so adding the
        # test song keeps the normal program icon in its launch position.
        subprocess.run(["mren", "-i", disk, "::START.TXT", "::SONG2.MID"], check=True)
        subprocess.run(["mcopy", "-o", "-i", disk, damaged, "::SONG2.MID"], check=True)
    # Three seconds of precisely known PCM peaks on the second and third channels.
    pcm = (
        args.waveform_wav.resolve()
        if args.waveform_wav
        else folder / "meter-reference.wav"
    )
    if not args.waveform_wav:
        with wave.open(str(pcm), "wb") as wav:
            wav.setparams((3, 2, 8000, 0, "NONE", "not compressed"))
            wav.writeframes(
                struct.pack("<6h", 0, 16384, 32767, 0, -16384, -32768) * 12000
            )
    with ExitStack() as stack:
        number = stack.enter_context((folder / "display").open("w"))
        xlog = stack.enter_context((folder / "xserver.log").open("w"))
        server = subprocess.Popen(
            [
                args.xvfb,
                "-displayfd",
                str(number.fileno()),
                "-screen",
                "0",
                "1600x900x24",
                "-nolisten",
                "tcp",
                "-noreset",
            ],
            pass_fds=(number.fileno(),),
            stdout=xlog,
            stderr=xlog,
        )
        stack.callback(stop, server)
        until(lambda: (folder / "display").read_text().strip(), "Xvfb failed to start")
        name = ":" + (folder / "display").read_text().strip()
        log = stack.enter_context((folder / "bench.log").open("w"))
        app = subprocess.Popen(
            [
                sys.executable,
                ROOT / "virtual_vs.py",
                "--disk",
                disk,
                "--rom",
                args.rom.resolve(),
                "--run-dir",
                run,
                *(["--sidecart-control"] if args.sidecart_control else []),
                "--sync",
                args.sync,
                "--meter-wav",
                str(pcm),
            ],
            env=dict(
                os.environ, DISPLAY=name, SDL_VIDEODRIVER="x11", SDL_AUDIODRIVER="dummy"
            ),
            stdout=log,
            stderr=log,
        )
        stack.callback(stop, app)
        until(
            lambda: (run / "control").exists() and (run / "state.json").exists(),
            "Pair did not start",
        )
        conn = display.Display(name)
        stack.callback(conn.close)
        time.sleep(1)
        exercise(run, conn, args.workflow, args.waveform_wav, args.sidecart_control)
        if app.wait(timeout=15):
            raise RuntimeError(
                "Virtual recorder failed, see " + str(folder / "bench.log")
            )
    if args.workflow == "sequence":
        data = subprocess.check_output(
            ["mtype", "-i", run / "studio.st", "::SONG1.MID"]
        )
        assert data[:14] == bytes.fromhex("4d546864 00000006 0000 0001 0018")
        assert int.from_bytes(data[18:22], "big") == len(data) - 22
        quarter = (60000000 // 121).to_bytes(3, "big")
        expected = (
            bytes.fromhex("00 ff 51 03")
            + quarter
            + bytes.fromhex(
                "5a 98 48 61 07 88 48 00 8139 98 48 61 05 88 48 00 "
                "01 98 48 61 01 88 48 00 5f ff 2f 00"
            )
        )
        assert data[22:] == expected, (data[22:].hex(" "), expected.hex(" "))

        def read_slot(filename):
            return subprocess.check_output(
                ["mtype", "-i", run / "studio.st", "::" + filename]
            )

        assert read_slot("SONG2.MID") == damaged.read_bytes()
        assert read_slot("SONG3.BAK") == data
        expected_edit = data[:26] + (60000000 // 122).to_bytes(3, "big") + data[29:]
        assert read_slot("SONG3.MID") == expected_edit
        print(
            "PASS damaged file preserved, rejected load left every MIDI event intact and overwrite retained the prior song"
        )
        print(
            "PASS floppy MIDI preserves channel, octave, velocity, tempo and releases at both copied bar boundaries"
        )
        return
    if args.workflow in ("joystick", "joystick-reload"):
        for name, contents in (("CFG", [1,23,17,18,19,0]), ("BAK", [1,16,17,18,19,10])):
            raw = subprocess.check_output(["mtype", "-i", run / "studio.st", "::JOYMAP." + name])
            assert json.loads(raw) == contents, (name, raw)
        print("PASS saved custom bindings and prior preset on floppy")
        return
    if args.waveform_wav or args.workflow in ("audio", "effects", "names"):
        return
    verify_route_template(run)
    saved = subprocess.check_output(["mtype", "-i", run / "studio.st", "::VSMIX.SYX"])
    assert (
        len(saved) == 54
        and saved[9:11] == bytes([127, 101])
        and saved[36:52] == bytes([64]) * 16
    )
    print(
        "PASS saved snapshot on emulated floppy contains virtual recorder levels and pans"
    )
    song = subprocess.check_output(["mtype", "-i", run / "studio.st", "::SONG1.MID"])
    assert song.startswith(b"MThd") and bytes.fromhex("90 3c 60") in song
    assert bytes.fromhex("80 3c 00") in song and song.endswith(
        bytes.fromhex("ff 2f 00")
    )
    print("PASS saved MIDI session contains the played note and release")
    take = subprocess.check_output(["mtype", "-i", run / "studio.st", "::SONG2.MID"])
    low, high = bytes.fromhex("b2 07 00"), bytes.fromhex("b2 07 7f")
    assert low not in song and high not in song
    assert take.count(low) == take.count(high) == 1 and take.index(low) < take.index(
        high
    )
    assert bytes.fromhex("90 3c 60") in take and bytes.fromhex("80 3c 00") in take
    assert take.startswith(b"MThd") and take.endswith(bytes.fromhex("ff 2f 00"))
    print("PASS slot 2 floppy file contains both recorded fader moves in order")
    metered = subprocess.check_output(["mtype", "-i", run / "studio.st", "::SONG3.MID"])
    assert metered == take, "Meter-only pass changed the saved MIDI arrangement"
    print(
        "PASS notes, automation and their timing survive capture with meters streaming"
    )


if __name__ == "__main__":
    main()
