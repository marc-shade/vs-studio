"""Build the Atari FX resource from the VS-1680 v2 MIDI Implementation, pp. 32-48."""

import json
import struct
from pathlib import Path

CATALOG = Path(__file__).with_name("vsfx.json")


def build_resource():
    groups = json.loads(CATALOG.read_text())
    if [group["algorithm"] for group in groups] != list(range(36)):
        raise ValueError("FX algorithms must be in recorder order")
    table = bytearray()
    records = bytearray()
    strings = bytearray()
    offsets = {}
    total = sum(len(group["fields"]) for group in groups)
    base = 4 + 36 * 6 + total * 8

    def name_offset(name):
        if name not in offsets:
            offsets[name] = base + len(strings)
            strings.extend(name.encode("ascii") + b"\0")
        return offsets[name]

    for group in groups:
        fields = group["fields"]
        table.extend(
            struct.pack(
                ">HHH",
                name_offset(group["name"]),
                4 + 36 * 6 + len(records),
                len(fields),
            )
        )
        end = 14
        for address, width, low, high, name in fields:
            if not (
                end <= address
                and address + width <= 128
                and width in (1, 2)
                and low <= high
                and (width == 1 or address % 2 == 0)
            ):
                raise ValueError((group["name"], name))
            end = address + width
            records.extend(
                struct.pack(">BBhhH", address, width, low, high, name_offset(name))
            )
    return b"FX01" + table + records + strings
