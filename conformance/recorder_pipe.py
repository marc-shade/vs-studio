#!/usr/bin/env python3
"""The VS-1680 model from virtual_vs_midi.py on two named pipes.

    recorder_pipe.py --rx PATH --tx PATH [--sync Clock|MTC] [--meter-wav FILE]

It reads MIDI from --rx and writes MIDI to --tx, and creates the pipes when they
do not exist. There is no Atari emulator and no window. Stop it with SIGTERM.

An audio command is answered only after the time a MIDI cable needs to carry
it, as VS Studio does not believe an answer that comes sooner.

Gaps / not covered: only the parameters of the model are answered, and all other
replies arrive faster than from the real recorder.
"""

import argparse
import os
import pathlib
import signal
import stat
import sys
import time
import wave

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parents[1]))
from virtual_vs_midi import Recorder, address  # noqa: E402

RATE_REGISTER = {48000: 0, 44100: 1, 32000: 2}
# A byte on a MIDI cable: ten bits at 31250 baud.
BYTE_TIME = 0.00032


def has_audio_command(data):
    """Whether a Roland message with command 5 is among the bytes."""
    messages = bytes(data).split(b"\xf0")
    return any(len(m) > 5 and m[0] == 0x41 and m[5] == 5 for m in messages)


def pipe(path):
    if not os.path.exists(path):
        os.mkfifo(path, 0o600)
    if not stat.S_ISFIFO(os.stat(path).st_mode):
        raise SystemExit(f"{path} exists and is not a named pipe")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--rx", required=True)
    parser.add_argument("--tx", required=True)
    parser.add_argument("--sync", choices=("Clock", "MTC"), default="Clock")
    parser.add_argument("--meter-wav")
    parser.add_argument("--song", default="Song 001")
    args = parser.parse_args()
    pipe(args.rx)
    pipe(args.tx)
    receive = os.open(args.rx, os.O_RDONLY | os.O_NONBLOCK)
    # Read and write, so that opening does not wait for the other side.
    send = os.open(args.tx, os.O_RDWR | os.O_NONBLOCK)

    def transmit(data, *_, **__):
        try:
            os.write(send, bytes(data))
        except BlockingIOError:
            pass  # A cable without a listener loses data too.

    source = wave.open(args.meter_wav, "rb") if args.meter_wav else None
    recorder = Recorder(transmit, sync=args.sync, meter_wav=source, song_name=args.song)
    recorder.params[address(1, 0, 0x0C)] = RATE_REGISTER[recorder.audio.rate]
    # The real recorder answers 0 for the unused registers between groups.
    for register in (*range(address(2, 1, 0x20), address(2, 6, 0x20)),
                     *range(address(2, 9, 0x20), address(2, 11, 0x20)),
                     *range(address(2, 11, 0x20), address(2, 15, 0)),
                     *range(address(2, 15, 0x60), address(2, 15, 0x7A)),
                     *range(address(2, 16, 0x3F), address(2, 17, 0x37)),
                     *(address(4, unit, at) for unit in range(4) for at in range(128))):
        recorder.params.setdefault(register, 0)
    recorder.params[address(2, 17, 0x36)] = 1  # EQ with three bands.
    # The model starts the send pans of tracks at 0, which the recorder does not have.
    for bus in range(5):
        pans = address(2, 11, 0x60) + 96 * bus
        recorder.params.update((pans + track, 64) for track in range(16))
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    print("ready", flush=True)
    while True:
        try:
            data = os.read(receive, 4096)
        except BlockingIOError:
            data = b""
        if data:
            if has_audio_command(data):
                time.sleep(BYTE_TIME * len(data))
            recorder.feed(data)
            # The model forgets a unit that loads a patch, whose contents it
            # does not know. The real recorder goes on answering.
            for unit in range(4):
                if address(4, unit, 1) not in recorder.params:
                    recorder.set_algorithm(unit, 1)
        recorder.tick()
        if not data:
            time.sleep(0.001)


if __name__ == "__main__":
    main()
