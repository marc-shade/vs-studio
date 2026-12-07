"""Virtual recorder track regions backed by interleaved PCM, in 16-sample blocks."""

from array import array
from collections import deque
from dataclasses import dataclass, replace
import math
import sys

MAX_BLOCK = (1 << 28) - 1


def pack(value, width):
    if not 0 <= value < 1 << (7 * width):
        raise ValueError("value outside MIDI field")
    return bytes((value >> shift) & 127 for shift in reversed(range(0, width * 7, 7)))


def unpack(data):
    value = 0
    for byte in data:
        value = value * 128 + byte
    return value


@dataclass(frozen=True)
class Region:
    start: int
    end: int
    channel: tuple[int, ...]
    offset: int

    def slice(self, start, end, position):
        return Region(
            position,
            position + end - start,
            self.channel,
            self.offset + start - self.start,
        )


class AudioTracks:
    def __init__(self, source, preload=True):
        self.source = source
        self.rate = source.getframerate() if source else 44100
        self.tracks = {}
        self.names = {}
        self.undo = deque(maxlen=999)
        self.redo = []
        if source and preload:
            blocks = (source.getnframes() + 15) // 16
            for channel in range(min(16, source.getnchannels())):
                self.tracks[channel * 16] = (Region(0, blocks, (channel,), 0),)

    def export_takes(self, destination):
        """Export dry mono PCM from the recorded regions, including silent gaps."""
        import wave
        destination.mkdir()
        for track, regions in sorted(self.tracks.items()):
            if not regions:
                continue
            end = max(region.end for region in regions)
            path = destination / f"TR{track // 16 + 1:02d}-V{track % 16 + 1:02d}.wav"
            with wave.open(str(path), "wb") as out:
                out.setparams((1, 2, self.rate, 0, "NONE", "not compressed"))
                for start in range(0, end, 2048):
                    samples = self.read(track, start, min(2048, end-start))
                    if sys.byteorder != "little":
                        samples.byteswap()
                    out.writeframesraw(samples.tobytes())

    def snapshot(self):
        return self.tracks.copy(), self.names.copy()

    def block(self, seconds):
        return min(MAX_BLOCK, int(seconds * self.rate / 16))

    def span(self, track, start, end):
        for region in self.tracks.get(track, ()):
            left, right = max(region.start, start), min(region.end, end)
            if left < right:
                yield region.slice(left, right, left)

    def overwrite(self, track, start, end, content=(), shift=0):
        left = list(self.span(track, 0, start))
        right = [
            replace(r, start=r.start + shift, end=r.end + shift)
            for r in self.span(track, end, MAX_BLOCK)
        ]
        self.tracks[track] = tuple(left + list(content) + right)

    def read(self, track, start, blocks):
        samples = array("h", [0]) * (blocks * 16)
        for region in self.span(track, start, start + blocks):
            source = self.source
            sample = region.offset * 16
            if source is None or sample >= source.getnframes():
                continue
            source.setpos(sample)
            chunk = array("h")
            chunk.frombytes(source.readframes((region.end - region.start) * 16))
            if sys.byteorder == "big":
                chunk.byteswap()
            channels = [chunk[i :: source.getnchannels()] for i in region.channel]
            channel = (
                channels[0]
                if len(channels) == 1
                else array(
                    "h",
                    (
                        max(-32768, min(32767, sum(frame)))
                        for frame in zip(*channels, strict=True)
                    ),
                )
            )
            offset = (region.start - start) * 16
            samples[offset : offset + len(channel)] = channel
        return samples

    def record_take(self, start, end, destinations):
        if not self.source or end <= start or not destinations:
            return
        self.undo.append(self.snapshot())
        self.redo.clear()
        limit = (self.source.getnframes() + 15) // 16
        for track, channel in destinations:
            content = ()
            channel = tuple(i for i in channel if i < self.source.getnchannels())
            if channel and start < limit:
                content = (Region(start, min(limit, end), channel, start),)
            self.overwrite(track, start, end, content)

    def command(self, data, position, stopped):
        """Return complete payloads for DT1 05 00 00, including recorder errors."""
        cmd = data[0]
        complete = [bytes([0x40])]
        error = [bytes([0x41, 4])]
        if cmd == 4 and len(data) == 1:
            now = pack(self.block(position), 4)
            return [b"\x42" + now + now]
        if cmd in (0x0C, 0x0D, 0x10, 0x0A, 0x0B):
            if len(data) < 3 or (track := unpack(data[1:3])) > 255:
                return error
            tag = data[1:3]
            if cmd == 0x0C and len(data) == 3:
                return [b"\x45" + tag + self.names.get(track, b" " * 16)]
            if (
                cmd == 0x0D
                and len(data) == 19
                and all(32 <= ch <= 126 for ch in data[3:])
            ):
                if not stopped:
                    return [bytes([0x41, 1])]
                self.undo.append(self.snapshot())
                self.redo.clear()
                self.names[track] = data[3:]
                return complete
            if cmd == 0x10 and len(data) == 3:
                # Event numbers enumerate regions in track order in this model.
                count = len(self.tracks.get(track, ()))
                first = sum(len(v) for k, v in self.tracks.items() if k < track)
                return [
                    b"\x48"
                    + tag
                    + pack(first if count else 65535, 3)
                    + pack(first + count - 1 if count else 65535, 3)
                    + pack(count, 3)
                ]
            if cmd in (0x0A, 0x0B) and len(data) == (15 if cmd == 0x0A else 13):
                start, length = unpack(data[3:7]), unpack(data[7:11])
                step = unpack(data[11:13]) if cmd == 0x0A else 1
                capacity = (unpack(data[-2:]) or 16384) - 5
                # A request exceeding the virtual recorder's transfer buffer receives Busy.
                if step < 1 or length < 1 or capacity < 1 or start + length > MAX_BLOCK:
                    return error
                if length > 65536 or (length + step - 1) // step > 16384:
                    return [bytes([0x41, 1])]
                output = bytearray()
                for t in range(start, start + length, step):
                    samples = self.read(track, t, min(step, start + length - t))
                    if cmd == 0x0A:
                        peak = max(abs(min(samples)), max(samples))
                        db = 20 * math.log10(peak / 32768) if peak else -127
                        output.append(max(0, min(127, round(db + 127))))
                    else:
                        for sample in samples:
                            output.extend(pack(sample & 65535, 3))
                if (len(output) + capacity - 1) // capacity > 16384:
                    return [bytes([0x41, 1])]
                response = bytes([0x43 if cmd == 0x0A else 0x44]) + tag
                return [
                    response + pack(i // capacity, 2) + output[i : i + capacity]
                    for i in range(0, len(output), capacity)
                ] + [bytes([0x41, 0])]
            return error
        if not stopped:
            return [bytes([0x41, 1])]
        if cmd == 2 and len(data) == 4:
            count = unpack(data[1:])
            if not 1 <= count <= len(self.undo):
                return error
            for _ in range(count):
                self.redo.append(self.snapshot())
                self.tracks, self.names = self.undo.pop()
            return complete
        if cmd == 3 and len(data) == 1 and self.redo:
            self.undo.append(self.snapshot())
            self.tracks, self.names = self.redo.pop()
            return complete
        before = self.snapshot()
        if cmd in (0x16, 0x1B) and len(data) == 7 and data[1:3] == b"\0\1":
            src, dst = unpack(data[3:5]), unpack(data[5:7])
            if max(src, dst) > 255 or src == dst:
                return error
            self.tracks[src], self.tracks[dst] = (
                self.tracks.get(dst, ()),
                self.tracks.get(src, ()),
            )
            if cmd == 0x1B:
                self.names[src], self.names[dst] = (
                    self.names.get(dst, b" " * 16),
                    self.names.get(src, b" " * 16),
                )
        elif cmd in (0x17, 0x18, 0x19) and len(data) == 13 and data[9:11] == b"\0\1":
            start, end, track = (
                unpack(data[1:5]),
                unpack(data[5:9]),
                unpack(data[11:13]),
            )
            if track > 255 or end <= start:
                return error
            if cmd == 0x17:
                if any(
                    r.end + end - start > MAX_BLOCK for r in self.tracks.get(track, ())
                ):
                    return error
                self.overwrite(track, start, start, shift=end - start)
            else:
                self.overwrite(
                    track, start, end, shift=start - end if cmd == 0x18 else 0
                )
        elif cmd in (0x14, 0x15) and len(data) == (25 if cmd == 0x14 else 24):
            start, end, anchor, target = (
                unpack(data[i : i + 4]) for i in (1, 5, 9, 13)
            )
            src, dst = unpack(data[-4:-2]), unpack(data[-2:])
            repeats, insert = (data[17], data[18]) if cmd == 0x14 else (1, data[17])
            pos = target + start - anchor
            duration = end - start
            if (
                data[-6:-4] != b"\0\1"
                or max(src, dst) > 255
                or duration <= 0
                or not 1 <= repeats <= 99
                or insert > 1
                or pos < 0
                or pos + duration * repeats > MAX_BLOCK
            ):
                return error
            pieces = list(self.span(src, start, end))
            if cmd == 0x15:
                self.overwrite(src, start, end)
            for i in range(repeats):
                point = pos + i * duration
                moved = [
                    r.slice(r.start, r.end, point + r.start - start) for r in pieces
                ]
                self.overwrite(
                    dst,
                    point,
                    point if insert else point + duration,
                    moved,
                    duration if insert else 0,
                )
        else:
            return [bytes([0x41, 3 if cmd not in range(0x1C) else 4])]
        self.undo.append(before)
        self.redo.clear()
        return complete
