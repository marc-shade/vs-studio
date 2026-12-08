"""Archive Hatari CPU exceptions with the original trace line and vector counts."""
from collections import Counter
import gzip
import json
from pathlib import Path
import re

EXCEPTION = re.compile(rb"cpu exception (\d+)\b")
REPEATS = re.compile(rb"^(\d+) repeats of: ")
# TOS uses both line-A and line-F. Both are counted in the full trace.
FAULT_VECTORS = {2, 3, 4, 5, 6, 7, 8, 9}


def archive(raw: Path):
    counts = Counter()
    fault_count = 0
    with raw.open("rb") as source, gzip.open(raw.with_suffix(".log.gz"), "wb", compresslevel=1) as compressed, \
            raw.with_name("cpu-faults.jsonl").open("w") as faults:
        for number, line in enumerate(source, 1):
            compressed.write(line)
            exception = EXCEPTION.search(line)
            if exception:
                vector = int(exception[1])
                repeats = REPEATS.match(line)
                count = int(repeats[1]) if repeats else 1
                counts[vector] += count
                if vector in FAULT_VECTORS:
                    fault_count += count
                    print(json.dumps(dict(line=number, vector=vector, count=count,
                                          trace=line.decode("ascii", "replace").rstrip())), file=faults)
    if not counts:
        raise RuntimeError("Hatari emitted no CPU exception records")
    raw.with_name("cpu-vectors.json").write_text(
        json.dumps(dict(vector_counts=counts, fault_events=fault_count), indent=2) + "\n")
    raw.unlink()
