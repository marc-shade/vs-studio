"""MIDI side of the VS Studio bench. Addresses are from VS-1680 Appendices pp. 35-44."""

import json
import math
from fx_catalog import CATALOG
import time
from virtual_audio import AudioTracks
from bisect import bisect_right
from collections import deque


def address(block, bank, offset):
    return (block << 14) + (bank << 7) + offset


def digits(value):
    return bytes((value >> 14, (value >> 7) & 127, value & 127))


def timecode(seconds):
    frames = int(max(0, seconds) * 30)
    return (
        (frames // 108000) % 24,
        (frames // 1800) % 60,
        (frames // 30) % 60,
        frames % 30,
    )


class MidiStream:
    """Reassemble DIN messages across reads, allowing realtime within any message."""

    def __init__(self):
        self.status = 0
        self.data = bytearray()
        self.exclusive = None

    def feed(self, chunk):
        for b in chunk:
            if b >= 248:
                yield bytes([b])
                continue
            if b == 247 and self.exclusive is not None:
                self.exclusive.append(b)
                yield bytes(self.exclusive)
                self.exclusive = None
                continue
            if b & 128:
                self.data.clear()
                self.exclusive = bytearray([240]) if b == 240 else None
                self.status = b if b < 240 or b in (241, 242, 243) else 0
                continue
            if self.exclusive is not None:
                self.exclusive.append(b)
                if len(self.exclusive) > 65536:
                    self.exclusive = None
            elif self.status:
                self.data.append(b)
                one = self.status in (241, 243) or self.status & 0xE0 == 0xC0
                if len(self.data) == (1 if one else 2):
                    yield bytes([self.status]) + self.data
                    self.data.clear()
                    if self.status >= 240:
                        self.status = 0


# CC number, mixer parameter address (bank, offset) for a sixteen-track group.
TRACK_CC = {
    7: (6, 32),
    10: (6, 96),
    12: (1, 64),
    13: (1, 96),
    14: (2, 0),
    15: (2, 32),
    16: (2, 64),
    17: (2, 96),
    18: (3, 0),
    19: (11, 64),
    20: (11, 96),
    21: (12, 32),
    22: (12, 64),
    23: (13, 0),
    24: (13, 32),
    25: (13, 96),
    26: (14, 0),
    27: (14, 64),
    28: (14, 96),
}
INPUT_CC = {
    cc + 59: (bank, offset + 16)
    for cc, (bank, offset) in TRACK_CC.items()
    if 12 <= cc <= 28
}
STATUS_NAMES = {
    0: "Source",
    1: "Play",
    2: "Armed",
    0x22: "Arm/source",
    0x40: "Source",
    0x41: "Muted",
}
STATUS = address(2, 0, 0)
TAKE = address(2, 0, 16)
LEVEL = address(2, 6, 32)
PAN = address(2, 6, 96)
METER_TX = address(0, 6, 0x55)

# Nonzero meter codes in dBFS, VS-1680 Appendices p. 25.
METER_DB = (
    -51,
    -48,
    -46,
    -44,
    -42,
    -40,
    -38,
    -36,
    -34,
    -32,
    -30,
    -28,
    -26,
    -25,
    -24,
    -23,
    -22,
    -21,
    -20,
    -19,
    -18,
    -17,
    -16,
    -15,
    -14,
    -13,
    -12.5,
    -12,
    -11,
    -10,
    -9,
    -8.5,
    -8,
    -7.5,
    -7,
    -6.5,
    -6,
    -5.5,
    -5,
    -4.5,
    -4,
    -3.5,
    -3,
    -2.5,
    -2.25,
    -2,
    -1.75,
    -1.5,
    -1.25,
    -1,
    -0.75,
    -0.5,
    -0.25,
    0,
)


def meter_code(samples):
    peak = max(abs(min(samples)), max(samples))
    db = 20 * math.log10(peak / 32768) if peak else -math.inf
    step = bisect_right(METER_DB, db)
    if 0 < step < len(METER_DB) and db - METER_DB[step - 1] >= METER_DB[step] - db:
        step += 1
    return step


class Recorder:
    def __init__(
        self, transmit, device=17, sync="Clock", clock=time.monotonic, meter_wav=None,
        song_name="Song 001", preload=True
    ):
        self.transmit = transmit
        self.device = device - 1
        self.sync = sync
        self.clock = clock
        self.mode = "Stopped"
        self.anchor = clock()
        self.base = 0.0
        self.next_pulse = self.anchor
        self.qframe = 0
        self.locators = [None] * 8
        self.message_no = 0
        self.log = deque(maxlen=160)
        self.counts = {"RX": 0, "TX": 0}
        self.clock_count = self.mtc_count = 0
        self.stream = MidiStream()
        self.params = {}
        name = song_name.encode("ascii")
        if not 1 <= len(name) <= 12 or any(c < 32 or c > 126 for c in name):
            raise ValueError("A VS song name needs 1 to 12 printable ASCII characters")
        for index, value in enumerate(name.ljust(12)):
            self.params[address(1, 0, index)] = value
        self.params[address(1, 0, 0x22)] = 0
        self.params[address(1, 0, 0x23)] = 1
        self.panel_midi = {address(0, 0, 0x13): self.device, address(0, 0, 0x14): 0,
                           address(0, 0, 0x15): 1, address(0, 0, 0x16): 1}
        self.params.update(self.panel_midi)
        self.params[address(0, 0, 0x1d)] = 1
        self.params[address(0, 6, 0x4a)] = 2
        self.set_sync(sync)
        self.patch_bank = [0] * 4
        self.patch = [None] * 4
        self.notes = [set() for _ in range(16)]
        self.activity = [float("-inf")] * 16
        self.next_meter = self.anchor
        self.meter_wav = meter_wav
        self.audio = AudioTracks(meter_wav, preload)
        self.punch_start = None
        self.track_meters = [0] * 16
        for bank, offset in TRACK_CC.values():
            self.group(address(2, bank, offset), 16, 0)
        for cc, (bank, offset) in INPUT_CC.items():
            self.group(
                address(2, bank, offset), 10, 64 if cc in (79, 81, 83, 85, 87) else 0
            )
        for key, count, value in [
            (STATUS, 16, 1),
            (TAKE, 16, 0),
            (LEVEL, 16, 100),
            (PAN, 16, 64),
            (address(2, 6, 48), 10, 100),
            (address(2, 6, 112), 10, 64),
            (address(2, 1, 32), 16, 0),
            (address(2, 1, 48), 10, 0),
            (address(2, 7, 32), 256, 0),
            (METER_TX, 1, 0),
        ]:
            self.group(key, count, value)
        # Scalar controls in the track and input mixer banks.
        self.strip_limits = {}
        for bank, offset, limit in ((11,32,2),(12,0,2),(12,96,2),(13,64,2),(14,32,2),
                                    (15,32,1),(15,64,1),(0,96,1),(17,64,8)):
            for first, count in ((offset,16),(offset+16,10)):
                for channel in range(count):
                    key = address(2, bank, first + channel)
                    self.strip_limits[key] = limit
                    self.params[key] = 0
        self.insert_owners = {}
        for unit in range(4):
            strip_mode = address(2, 3, 0x20) + unit * 96
            master_mode = address(2, 17, 0x16) + unit * 3
            for ch in range(26):
                mode = strip_mode + ch
                self.insert_owners[mode] = unit
                for field, limit in enumerate((4, 8, 8)):
                    key = mode + field * 32
                    self.strip_limits[key] = limit
                    self.params[key] = 0 if field == 0 else 7
            self.insert_owners[master_mode] = unit
            for field, limit in enumerate((1, 8, 8)):
                self.strip_limits[master_mode + field] = limit
                self.params[master_mode + field] = 0 if field == 0 else 7
        for bus in range(16):
            self.group(address(2, 9, 32) + 16 * bus, 10, 0)
        self.fx_catalog = json.loads(CATALOG.read_text())
        for fx in range(4):
            self.set_algorithm(fx, fx % 2)
            self.params[self.return_level(fx)] = 100

    def set_sync(self, sync):
        self.params[address(0, 0, 0x20)] = {"Clock": 2, "MTC": 1}[sync]
        self.sync = sync
        self.qframe = 0
        self.next_pulse = self.clock()

    def set_algorithm(self, unit, algorithm):
        if algorithm not in range(36) or (
            unit % 2 and algorithm in (0, 17, 27, 28, 35)
        ):
            return False
        base = address(4, unit, 0)
        group = self.fx_catalog[algorithm]
        self.group(base, 128, 0)
        self.params[base + 1] = algorithm
        for i, ch in enumerate(group["name"][:12].ljust(12)):
            self.params[base + 2 + i] = ord(ch)
        # Start virtual controls at zero or their nearest legal value.
        for offset, width, low, high, _ in group["fields"]:
            value = min(high, max(low, 0))
            if width == 2:
                self.params[base + offset] = (value >> 7) & 127
            self.params[base + offset + width - 1] = value & 127
        return True

    def group(self, start, count, value):
        self.params.update((i, value) for i in range(start, start + count))

    @staticmethod
    def return_level(unit):
        return address(2, 16, 0x3F) + unit * 0x16

    def position(self):
        speed = {"Playing": 1, "Recording": 1, "Forward": 4, "Rewind": -4}.get(
            self.mode, 0
        )
        return max(0, self.base + (self.clock() - self.anchor) * speed)

    def record(self, direction, packet, description):
        self.counts[direction] += len(packet)
        self.message_no += 1
        self.log.append((self.message_no, direction, description, bytes(packet)))

    def send(self, packet, description, timing=False):
        packet = bytes(packet)
        self.transmit(packet)
        if timing:
            self.counts["TX"] += len(packet)
        else:
            self.record("TX", packet, description)

    def transport(self, cmd):
        now = self.clock()
        previous = self.mode
        self.base, self.anchor = self.position(), now
        modes = {
            1: "Stopped",
            2: "Playing",
            3: "Playing",
            4: "Forward",
            5: "Rewind",
            6: "Recording",
            7: "Playing",
        }
        self.mode = modes[cmd]
        if (
            previous == "Recording"
            and self.mode != "Recording"
            and self.punch_start is not None
        ):
            self.audio.record_take(
                self.punch_start[0], self.audio.block(self.base), self.punch_start[1]
            )
            self.punch_start = None
        if self.mode == "Recording" and previous != "Recording":
            destinations = []
            for ch in range(16):
                if self.params[STATUS + ch] not in (2, 0x22):
                    continue
                inputs = tuple(
                    i for i in range(10) if self.params[address(2, 9, 32) + ch * 16 + i]
                )
                if inputs:
                    destinations.append((ch * 16 + self.params[TAKE + ch], inputs))
            self.punch_start = (self.audio.block(self.base), destinations)
        was_running = previous in ("Playing", "Recording")
        running = self.mode in ("Playing", "Recording")
        if running and not was_running:
            self.next_pulse, self.qframe = now, 0
            if self.sync == "Clock":
                self.song_position()
                self.send(
                    [250 if self.base == 0 else 251],
                    "Start" if self.base == 0 else "Continue",
                )
        elif not running and was_running and self.sync == "Clock":
            self.send([252], "Stop")
        return self.mode

    def song_position(self):
        # A virtual session uses 120 BPM and six MIDI clocks per SPP unit.
        steps = min(16383, int(self.position() * 8))
        self.send((242, steps & 127, steps >> 7), "Song position")

    def locate(self, seconds):
        self.base, self.anchor = seconds, self.clock()
        if self.sync == "Clock":
            self.song_position()

    def tick(self):
        now = self.clock()
        if now >= self.next_meter:
            self.next_meter = now + 0.125
            if self.meter_wav is not None:
                self.track_meters = [0] * 16
                if self.mode in ("Playing", "Recording"):
                    start = self.audio.block(self.position())
                    blocks = max(1, self.audio.rate // 128)
                    for ch in range(16):
                        track = 16 * ch + self.params[TAKE + ch]
                        if self.audio.tracks.get(track):
                            self.track_meters[ch] = meter_code(
                                self.audio.read(track, start, blocks)
                            )
            if self.params[METER_TX]:
                # Track mixer IDs 0..15 and input mixer IDs 16..25.
                levels = self.track_meters + [0] * 10
                self.send(
                    b"".join(bytes((175, i, v)) for i, v in enumerate(levels)),
                    "Mixer meters",
                    timing=True,
                )
        if self.mode not in ("Playing", "Recording"):
            return
        interval = 1 / (48 if self.sync == "Clock" else 120)
        # Do not burst stale clocks after a host suspend or a debugger pause.
        if now - self.next_pulse > 0.2:
            self.next_pulse, self.qframe = now, 0
        while self.next_pulse <= now:
            if self.sync == "Clock":
                self.send([248], "Clock", timing=True)
                self.clock_count += 1
            else:
                if self.qframe == 0:
                    h, m, s, f = timecode(self.position())
                    self.nibbles = (
                        f & 15,
                        f >> 4,
                        s & 15,
                        s >> 4,
                        m & 15,
                        m >> 4,
                        h & 15,
                        6 | (h >> 4),
                    )
                self.send(
                    [241, 16 * self.qframe + self.nibbles[self.qframe]],
                    "MTC",
                    timing=True,
                )
                self.mtc_count += 1
                self.qframe = (self.qframe + 1) % 8
            self.next_pulse += interval

    def dt1(self, start, values):
        body = digits(start) + bytes(values)
        return (
            bytes((240, 65, self.device, 0, 14, 18))
            + body
            + bytes(((-sum(body)) & 127, 247))
        )

    def control(self, channel, cc, value):
        if cc == 3:
            key, value = STATUS + channel, (0x41, 1, 2, 0)[value // 32]
            old = self.params[key]
            if self.mode in ("Playing", "Recording") and old != value:
                allowed = {(1, 0x41), (0, 0x41), (0x41, 1)}
                if self.mode == "Playing":
                    allowed.update(((0, 2), (2, 0)))
                if (old, value) not in allowed:
                    return "Track status change declined"
        elif cc in TRACK_CC:
            bank, offset = TRACK_CC[cc]
            key = address(2, bank, offset) + channel
        elif cc in INPUT_CC and channel < 10:
            bank, offset = INPUT_CC[cc]
            key = address(2, bank, offset) + channel
        elif cc in (68, 70) and channel < 10:
            key = address(2, 6, 48 if cc == 68 else 112) + channel
        elif cc == 68 and 11 <= channel <= 14:
            key = self.return_level(channel - 11)
        elif cc in (0, 32) and channel < 4:
            if cc == 32:
                self.patch_bank[channel] = value
            return f"FX {channel + 1} bank select {value}"
        else:
            return f"Unmodeled CC {cc} on channel {channel + 1}"
        self.params[key] = max(1, value) if cc in (10, 70) else value
        return (
            f"Ch {channel + 1}   CC {cc}   {self.params[key]}"
            if cc != 3
            else f"Track {channel + 1}   {STATUS_NAMES[value]}"
        )

    def sysex(self, p):
        if p[1:-1] in (bytes((126, self.device, 6, 1)), bytes((126, 127, 6, 1))):
            self.send(
                [240, 126, self.device, 6, 2, 65, 14, 1, 0, 0, 0, 0, 0, 1, 247],
                "VS-1680 identity",
            )
            return "Device inquiry"
        if len(p) >= 6 and p[1] == 127 and p[2] in (127, self.device) and p[3] == 6:
            cmd = p[4]
            if cmd in range(1, 8) and len(p) == 6:
                return "MMC " + self.transport(cmd)
            if (
                len(p) == 9
                and p[4:6] == bytes((0x4C, 2))
                and 8 <= p[6] < 16
                and p[7] == 1
            ):
                slot = p[6] - 8
                self.locators[slot] = self.position()
                return f"Store locator {slot + 1}"
            if p[4:7] == bytes((68, 2, 0)) and len(p) == 9 and 8 <= p[7] < 16:
                n = p[7] - 8
                if self.locators[n] is None:
                    return f"Locator {n + 1} unset"
                self.locate(self.locators[n])
                return f"Locate {n + 1}"
            if p[4:7] == bytes((68, 6, 1)) and len(p) == 13:
                h, m, s, f, sub = p[7:12]
                rate = (24, 25, 29.97, 30)[(h >> 5) & 3]
                if (h & 31) > 23 or m >= 60 or s >= 60 or f >= rate or sub >= 100:
                    return "Invalid locate time"
                self.locate((h & 31) * 3600 + m * 60 + s + (f + sub / 100) / rate)
                return "Locate time"
            return "Unmodeled MMC"
        if (
            len(p) < 11
            or p[1] != 65
            or p[2] not in (self.device, 127)
            or p[3:5] != bytes((0, 14))
        ):
            return "Ignored SysEx"
        cmd, body = p[5], p[6:-2]
        if (sum(body) + p[-2]) & 127:
            return "Rejected checksum"
        start = address(*body[:3])
        if cmd == 18 and start == address(5, 0, 0) and len(body) > 3:
            for reply in self.audio.command(
                body[3:], self.position(), self.mode == "Stopped"
            ):
                self.send(self.dt1(start, reply), f"Remote response {reply[0]:02x}")
            return f"Remote command {body[3]:02x}"
        if body[0] == 4 and body[1] < 4:
            unit = body[1]
            if unit % 2 and self.params.get(address(4, unit - 1, 1)) in (27, 28, 35):
                return "Effect unit occupied by paired algorithm"
            if cmd == 18 and body[2] == 0 and len(body) == 5:
                alg = body[3] * 128 + body[4]
                if not self.set_algorithm(unit, alg):
                    return "Algorithm unavailable on unit"
                return f"FX {unit + 1} algorithm {alg}"
            if cmd == 18 and body[2] >= 14:
                alg = self.params.get(address(4, unit, 1))
                if alg is None or body[2] % 2 or len(body) != 5:
                    return "Invalid effect parameter pair"
                pair = body[3:]
                fields = [
                    f for f in self.fx_catalog[alg]["fields"] if f[0] & ~1 == body[2]
                ]
                if not fields:
                    return "Reserved effect parameter"
                for offset, width, low, high, _ in fields:
                    value = pair[offset % 2] if width == 1 else pair[0] * 128 + pair[1]
                    sign = 64 if width == 1 else 8192
                    if low < 0 and value & sign:
                        value -= 2 * sign
                    if not low <= value <= high:
                        return "Effect parameter outside range"
        if cmd == 17 and len(body) == 6:
            n = address(*body[3:])
            if not 0 < n <= 512 or any(
                i not in self.params for i in range(start, start + n)
            ):
                return "Unmodeled read " + body[:3].hex(" ")
            self.send(
                self.dt1(start, [self.params[i] for i in range(start, start + n)]),
                "Parameter reply",
            )
            return f"Read {n} at " + body[:3].hex(" ")
        if cmd == 18 and len(body) > 3:
            if start == address(0, 0, 0x20) and len(body) == 4 and body[3] in (1, 2):
                self.set_sync("MTC" if body[3] == 1 else "Clock")
                return f"Sync generator {self.sync}"
            if body[0] == 1:
                if start != address(1, 0, 0) or len(body[3:]) != 12 or any(c < 32 or c > 126 for c in body[3:]):
                    return "Unsupported song field write"
            changes = dict(enumerate(body[3:], start))
            for key, value in changes.items():
                if key in self.panel_midi or key in (address(0, 0, 0x1d), address(0, 6, 0x4a), address(0, 0, 0x20)):
                    return "Unsupported setup write"
                if key not in self.params:
                    return "Unmodeled write " + digits(key).hex(" ")
                if value > self.strip_limits.get(key, 127):
                    return "Strip setting outside range"
                if TAKE <= key < TAKE + 16 and (value > 15 or self.mode != "Stopped"):
                    return "V-Track write declined"
                if STATUS <= key < STATUS + 16 and value not in STATUS_NAMES:
                    return "Invalid track status"
            # An exclusive or series insert occupies both sides. L and R
            # may be used by different strips, each side at most once.
            for unit in {self.insert_owners[k] for k in changes if k in self.insert_owners}:
                occupied = 0
                for key, owner in self.insert_owners.items():
                    if owner == unit:
                        mode = changes.get(key, self.params[key])
                        sides = (0, 3, 1, 2, 3)[mode]
                        if occupied & sides:
                            return "Effect insert already assigned"
                        occupied |= sides
            self.params.update(changes)
            return f"Write {len(changes)} at " + body[:3].hex(" ")
        return "Unmodeled Roland message"

    def feed(self, chunk):
        for packet in self.stream.feed(chunk):
            status = packet[0]
            if status == 240:
                # Display requests before replies even when answered synchronously.
                self.record("RX", packet, "SysEx")
                index = self.message_no
                desc = self.sysex(packet)
                for i in range(len(self.log) - 1, -1, -1):
                    if self.log[i][0] == index:
                        self.log[i] = (index, "RX", desc, packet)
                        break
                continue
            ch = status & 15
            if status < 240:
                self.activity[ch] = self.clock()
            kind = status & 240
            if kind == 176:
                desc = self.control(ch, packet[1], packet[2])
            elif kind in (128, 144):
                on = kind == 144 and packet[2] != 0
                if on:
                    self.notes[ch].add(packet[1])
                else:
                    self.notes[ch].discard(packet[1])
                desc = f"Ch {ch + 1} note {packet[1]} " + ("on" if on else "off")
            elif kind == 192 and ch < 4:
                bank = self.patch_bank[ch]
                if bank in range(5) and packet[1] < (10 if bank == 2 else 100):
                    self.patch[ch] = (bank, packet[1])
                    # Factory and user parameter dumps are separate from the
                    # bank/program selector. Do not return the previous patch.
                    base = address(4, ch, 0)
                    for key in range(base, base + 128):
                        self.params.pop(key, None)
                    desc = f"FX {ch + 1}   bank {bank}   program {packet[1]}"
                else:
                    desc = "Invalid effect patch"
            else:
                desc = "MIDI " + hex(status)
            self.record("RX", packet, desc)
