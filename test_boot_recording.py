"""Cold-boot a TOS 1.00 Studio control disk and record two WAV inputs through MIDI."""

import argparse
from array import array
from contextlib import ExitStack
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import wave

from test_studio_hatari import stop, until

REPO = Path(__file__).resolve().parent


def exercise(root, duration):
    link = root / "studio.link"

    def ctl(*words):
        cmd = [
            sys.executable,
            REPO / "sidecart/control.py",
            "--link",
            link,
            *map(str, words),
        ]
        result = subprocess.run(cmd, check=True, text=True, capture_output=True)
        state = json.loads(result.stdout)
        print("INPUT", *words, state.get("notice"), flush=True)
        time.sleep(0.25)
        return state

    def state():
        return json.loads((root / "state.json").read_text())

    def check(label, pred, seconds=18):
        deadline = time.monotonic() + seconds
        while time.monotonic() < deadline:
            if pred():
                print("PASS", label, flush=True)
                return
            time.sleep(0.12)
        raise RuntimeError(label)

    def events(*lines):
        with (root / "control").open("w") as f:
            f.write("\n".join(lines) + "\n")

    def packets():
        # The recorder appends JSON lines while the Atari and this reader run.
        with (root / "traffic.jsonl").open() as log:
            return [json.loads(line) for line in log if line.endswith("\n")]

    def midi(hexprefix):
        return any(
            r["direction"] == "TX" and r["hex"].startswith(hexprefix) for r in packets()
        )

    check(
        "GEM executed the normal path from cold boot",
        lambda: (
            (root / "gemdos.log").exists()
            and 'Pexec(0, "C:\\VSSTUDIO\\VSTUDIO.PRG"'
            in (root / "gemdos.log").read_text()
        ),
        55,
    )
    assert ctl("info")["page"] == "Tracks"
    events(
        "hatari-event keydown 0x2a",
        "hatari-event keypress 0x3b",
        "hatari-event keyup 0x2a",
    )
    check(
        "Atari Shift-F1 requested current song and received title Studio Duet",
        lambda: midi("f0 41 10 00 0e 12 01 00 00 53 74 75 64 69 6f 20 44 75 65 74"),
    )
    assert ctl("info")["page"] == "Session"
    # Use IKBD key events for the Atari-side bindings.

    events("hatari-event keypress 0x3c")
    check(
        "F2 reread current song count",
        lambda: (root / "traffic.jsonl").read_text().count("Read 2 at 01 00 22") >= 2,
    )
    ctl("screen", root / "song-guide.png")
    events("hatari-event keypress 0x3e")
    song = root / "C/VSSTUDIO/SONG1.MID"
    check(
        "F4 created MIDI session in normal folder",
        lambda: song.exists() and song.read_bytes().startswith(b"MThd"),
    )
    ctl("key", "shift-f1")
    time.sleep(0.5)
    ctl("click", 572, 56)
    for char in "Duet master":
        ctl("key", char)
    ctl("key", "enter")
    check(
        "named song write came back from recorder",
        lambda: midi("f0 41 10 00 0e 12 01 00 00 44 75 65 74 20 6d 61 73 74 65 72 20"),
    )
    check(
        "Atari verified the rename",
        lambda: ctl("info")["notice"] == "VS song rename confirmed.",
    )
    for key, expected in (
        ("shift-f2", "Audio"),
        ("shift-f3", "Tracks"),
        ("shift-f4", "Tracks"),
        ("shift-f5", "Session"),
        ("shift-f6", "Tracks"),
        ("shift-f3", "Tracks"),
    ):
        assert ctl("key", key)["page"] == expected
    for page, key in [
        ("Tracks", "f5"),
        ("Takes", "f6"),
        ("Tracks", "f7"),
        ("Arrange", "f8"),
    ]:
        assert ctl("key", key)["page"] == page
    ctl("page", "session")
    ctl("click", 550, 161)
    check(
        "Atari read seven MIDI setup fields",
        lambda: ctl("info")["notice"] == "MIDI setup received.",
    )
    check(
        "setup reads panel-only configuration from the recorder",
        lambda: midi("f0 41 10 00 0e 12 00 00 13 10 00 01 01"),
    )
    ctl("screen", root / "midi-setup.png")
    ctl("click", 320, 148)
    check(
        "Atari read back MTC selection",
        lambda: (
            ctl("info")["notice"] == "VS confirmed clock generator."
            and midi("f0 41 10 00 0e 12 00 00 20 01")
        ),
    )
    ctl("key", "f9")
    check(
        "selected MTC generator sends quarter frames", lambda: state()["mtc_pieces"] > 0
    )
    ctl("key", "f10")
    ctl("click", 443, 148)
    check(
        "Atari restored the MIDI clock generator",
        lambda: (
            ctl("info")["notice"] == "VS confirmed clock generator."
            and state()["sync"] == "Clock"
        ),
    )
    ctl("key", "f5")
    ctl("click", 20, 45)
    ctl("click", 100, 45)
    check(
        "only tracks 1 and 2 armed",
        lambda: (
            [i for i, t in enumerate(state()["tracks"]) if t["status"] == "Armed"]
            == [0, 1]
        ),
    )
    ctl("desk", "routing")
    ctl("click", 312, 31)
    ctl("click", 405, 31)
    time.sleep(0.65)
    ctl("click", 23, 78)
    check(
        "bus 1 readback input 1 only", lambda: midi("f0 41 10 00 0e 12 02 09 20 01 00")
    )
    ctl("click", 235, 31)
    ctl("click", 405, 31)
    time.sleep(0.65)
    ctl("click", 103, 78)
    check(
        "bus 2 readback input 2 only", lambda: midi("f0 41 10 00 0e 12 02 09 30 00 01")
    )
    ctl("transport", "zero")
    assert ctl("transport", "record")["prompt"] == "record"
    ctl("confirm", "yes", "record")
    check(
        "recorded both inputs for the source duration",
        lambda: state()["mode"] == "Recording" and state()["seconds"] >= duration,
        duration + 12,
    )
    ctl("transport", "punch-out")
    check("punched out to Play", lambda: state()["mode"] == "Playing")
    ctl("key", "f10")
    ctl("key", "f5")
    ctl("click", 20, 45)
    ctl("click", 100, 45)
    check(
        "two takes returned to playback",
        lambda: all(t["status"] == "Play" for t in state()["tracks"][:2]),
    )
    ctl("drag", 18, 90, 18, 86)
    ctl("drag", 99, 90, 99, 94)
    ctl("drag", 30, 166, 19, 166)
    ctl("drag", 112, 166, 136, 166)
    check(
        "two distinct fader levels and stereo pan",
        lambda: (
            state()["tracks"][0]["pan"] < 64 < state()["tracks"][1]["pan"]
            and state()["tracks"][0]["level"] > state()["tracks"][1]["level"]
        ),
    )
    ctl("key", "f7")
    ctl("click", 210, 31)
    ctl("click", 292, 31)
    time.sleep(0.7)
    ctl("click", 389, 31)
    ctl("click", 524, 31)
    ctl("confirm", "yes", "change-effect")
    check(
        "Stereo Delay Chorus on FX2",
        lambda: "FX 2 algorithm 2" in (root / "traffic.jsonl").read_text(),
    )
    ctl("desk", "tracks-1-8")
    ctl("click", 20, 31)
    ctl("desk", "eq-aux")
    ctl("click", 480, 49)
    check(
        "track FX2 send set",
        lambda: any(
            bytes.fromhex(r["hex"])[0] & 0xF0 == 0xB0
            and bytes.fromhex(r["hex"])[1] == 21
            and bytes.fromhex(r["hex"])[2] > 0
            for r in packets()
            if r["direction"] == "RX" and len(bytes.fromhex(r["hex"])) == 3
        ),
    )
    ctl("click", 620, 30)
    ctl("click", 60, 59)  # FX2 send mode
    ctl("click", 395, 82)  # Post-fader, after the returned switch value
    check(
        "FX2 post-fader mode read back for track 1",
        lambda: midi("f0 41 10 00 0e 12 02 0c 00 02"),
    )
    assert ctl("info")["notice"] == "VS confirmed strip setting."
    # FX3 is separate from the FX2 post-fader send. Split its sides
    # between track 1 and input 1, then transfer the unit to master.
    ctl("click", 380, 30)
    ctl("click", 238, 49)

    def insert_choice(row, value, expected, notice="VS confirmed insert setting."):
        start = len(packets())
        ctl("click", 145 + 54 * value, 77 + 29 * row)
        check(
            "insert read-back " + expected,
            lambda: any(
                r["direction"] == "TX"
                and r["hex"].startswith("f0 41 10 00 0e 12 " + expected)
                for r in packets()[start:]
            ),
        )
        assert ctl("info")["notice"] == notice

    insert_choice(0, 2, "02 04 60 02")
    insert_choice(1, 6, "02 05 00 06")
    insert_choice(2, 8, "02 05 20 08")
    ctl("click", 535, 30)
    insert_choice(0, 3, "02 04 70 03")
    ctl("click", 555, 49)
    insert_choice(0, 1, "02 11 1c 00", "VS returned a different insert setting.")
    ctl("click", 405, 49)
    insert_choice(0, 0, "02 04 70 00")
    ctl("click", 535, 30)
    insert_choice(0, 0, "02 04 60 00")
    ctl("click", 555, 49)
    insert_choice(0, 1, "02 11 1c 01")
    insert_choice(1, 5, "02 11 1d 05")
    insert_choice(2, 8, "02 11 1e 08")
    ctl("screen", root / "master-insert.png")
    insert_choice(0, 0, "02 11 1c 00")
    ctl("page", "session")
    ctl("click", 478, 148)
    ctl("key", "f5")
    ctl("transport", "zero")
    ctl("key", "f9")
    check(
        "playback has PCM on both recorded tracks",
        lambda: (
            state()["mode"] == "Playing"
            and all(t["meter"] > 0 for t in state()["tracks"][:2])
        ),
    )
    ctl("screen", root / "playback.png")
    ctl("key", "f10")
    check(
        "Stop returns meters to silence",
        lambda: (
            state()["mode"] == "Stopped"
            and not any(t["meter"] for t in state()["tracks"])
        ),
    )
    before_exit = (root / "gemdos.log").stat().st_size
    ctl("key", "q")
    check(
        "exit returned to GEM",
        lambda: "Pterm(0)" in (root / "gemdos.log").read_text()[before_exit:],
    )
    events("hatari-shortcut quit")


def verify_tracks(root, source):
    with wave.open(str(source), "rb") as wav:
        frames = wav.getnframes()
        rate = wav.getframerate()
        expected = array("h")
        expected.frombytes(wav.readframes(frames))
    files = sorted((root / "takes").glob("*.wav"))
    assert [p.name for p in files] == ["TR01-V01.wav", "TR02-V01.wav"]
    for channel, path in enumerate(files):
        with wave.open(str(path), "rb") as wav:
            assert (wav.getnchannels(), wav.getsampwidth(), wav.getframerate()) == (
                1,
                2,
                rate,
            )
            actual = array("h")
            actual.frombytes(wav.readframes(wav.getnframes()))
        # Regions end on sixteen-sample block boundaries.
        assert actual[:frames] == expected[channel::2]
        assert len(actual) - frames < 16 and not any(actual[frames:])
        print(f"PASS {path.name} matched {frames} source samples")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("rom", "disk", "startgem", "input-wav"):
        parser.add_argument("--" + arg, type=Path, required=True)
    args = parser.parse_args()
    with wave.open(str(args.input_wav), "rb") as wav:
        if wav.getnchannels() != 2 or wav.getsampwidth() != 2 or not wav.getnframes():
            parser.error(
                "use a nonempty stereo 16-bit PCM WAV with signal in both channels"
            )
        duration = wav.getnframes() / wav.getframerate()
    root = Path(tempfile.mkdtemp(prefix="vs-song-test-"))
    run = root / "run"
    print("Evidence", root, flush=True)
    with ExitStack() as stack:
        display = stack.enter_context((root / "display").open("w"))
        log = stack.enter_context((root / "bench.log").open("w"))
        server = subprocess.Popen(
            [
                "Xvfb",
                "-displayfd",
                str(display.fileno()),
                "-screen",
                "0",
                "1600x900x24",
                "-nolisten",
                "tcp",
                "-noreset",
            ],
            pass_fds=(display.fileno(),),
            stdout=log,
            stderr=log,
        )
        stack.callback(stop, server)
        until(lambda: (root / "display").read_text().strip(), "Xvfb startup")
        env = dict(
            os.environ,
            DISPLAY=":" + (root / "display").read_text().strip(),
            SDL_VIDEODRIVER="x11",
            SDL_AUDIODRIVER="dummy",
        )
        pair = subprocess.Popen(
            [
                sys.executable,
                REPO / "virtual_vs.py",
                "--rom",
                args.rom,
                "--disk",
                args.disk,
                "--sidecart-control",
                "--startgem",
                args.startgem,
                "--song-name",
                "Studio Duet",
                "--input-wav",
                args.input_wav,
                "--run-dir",
                run,
            ],
            env=env,
            stdout=log,
            stderr=log,
        )
        stack.callback(stop, pair)
        exercise(run, duration)
        assert pair.wait(15) == 0
    verify_tracks(run, args.input_wav)


if __name__ == "__main__":
    main()
