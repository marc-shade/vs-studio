"""Index the addressed rows of Roland's VS-1680 v2 parameter map (printed pp. 22–31)."""

import argparse
import csv
from pathlib import Path
import re
import subprocess
import sys

ADDRESS = r"0[0-4] [0-9A-F]{2} [0-9A-F]{2}"
START = re.compile(rf"\|\s*({ADDRESS})(#?)\s*\|")
ROW = re.compile(rf"\|\s*({ADDRESS})(#?)\s*\|([^|\n]*)\|([^|\n]*)\|")


def mapping(bank, group, offset):
    if bank == 0:
        if (group == 0 and offset in (0x13, 0x14, 0x15, 0x16, 0x1D, 0x20)) or (
            group,
            offset,
        ) == (6, 0x4A):
            return "Session / VS MIDI setup"
        if (group, offset) in ((6, 0x55), (6, 0x56)):
            return "Meter TX or FX board status"
    elif bank == 1 and group == 0:
        if offset < 12 or offset in (0x22, 0x23):
            return "Session / Songs"
    elif bank == 2:
        index = group * 128 + offset
        relative = index - (3 * 128 + 0x20)
        if 0 <= relative < 4 * 96 and relative % 32 < 26:
            return "EQ / AUX / FX inserts (strip)"
        if group == 17 and 0x16 <= offset <= 0x21:
            return "EQ / AUX / FX inserts (master)"
        if group == 0 and offset < 32:
            return "Tracks / Takes"
        if group == 6 and (32 <= offset < 58 or 96 <= offset < 122):
            return "Track or input fader and pan"
        if any(
            group == g and 0 <= offset - base < 26
            for g, base in (
                (0, 96),
                (11, 32),
                (12, 0),
                (12, 96),
                (13, 64),
                (14, 32),
                (15, 32),
                (15, 64),
                (17, 64),
            )
        ):
            return "EQ / AUX / SW"
        if any(
            group == g and 0 <= offset - base < 26
            for g, base in (
                (1, 32),
                (1, 64),
                (1, 96),
                (2, 0),
                (2, 32),
                (2, 64),
                (2, 96),
                (3, 0),
                (11, 64),
                (11, 96),
                (12, 32),
                (12, 64),
                (13, 0),
                (13, 32),
                (13, 96),
                (14, 0),
                (14, 64),
                (14, 96),
            )
        ):
            return "EQ / AUX"
        bus_offset = (group - 7) * 128 + offset - 32
        if 0 <= bus_offset < 256 or (256 <= bus_offset < 512 and bus_offset % 16 < 10):
            return "Recording bus routing"
        if (group, offset) in ((16, 0x3F), (16, 0x55), (16, 0x6B), (17, 1)):
            return "FX return level"
    elif bank == 3 and group == 0 and offset < 32:
        return "Session locators via MMC"
    elif bank == 4 and group < 4:
        return "Effects (algorithm-specific fields in vsfx.json)"
    return "Review for native control"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("pdf", type=Path, help="VS1680v2_MIDIImp.pdf")
    args = parser.parse_args()
    text = subprocess.check_output(
        ["pdftotext", "-layout", "-f", "22", "-l", "31", str(args.pdf), "-"],
        text=True,
    )
    pages = text.rstrip("\f\n").split("\f")
    if (
        len(pages) != 10
        or "●System Parameter" not in pages[0]
        or "●Effect parameters" not in pages[-1]
    ):
        parser.error(
            "expected the VS-1680 version 2 implementation, printed pages 22 through 31"
        )
    pages[0] = pages[0].split("●System Parameter", 1)[1]
    rows = []
    for page, body in enumerate(pages, 22):
        matches = ROW.findall(body)
        if [(a, marker) for a, marker, _, _ in matches] != START.findall(body):
            parser.error(f"an address row on page {page} needs manual review")
        for address, marker, encoding, printed in matches:
            bank, group, offset = bytes.fromhex(address)
            label = printed.strip()
            kind = "Continuation byte" if marker else "Address row"
            if "reserved" in label.lower() or "dummy" in label.lower():
                control = "Reserved"
            else:
                control = mapping(bank, group, offset)
            rows.append(
                (address + marker, page, encoding.strip(), label, kind, control)
            )
    writer = csv.writer(sys.stdout)
    writer.writerow(
        (
            "address",
            "printed_page",
            "data_column",
            "first_remark_line",
            "row_type",
            "studio_surface",
        )
    )
    writer.writerows(sorted(rows, key=lambda r: (r[0], r[1])))
    print(
        f"Indexed {len(rows)} printed address rows across {len(pages)} pages.",
        file=sys.stderr,
    )


if __name__ == "__main__":
    main()
