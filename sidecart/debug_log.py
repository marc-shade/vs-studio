"""Private append-only JSON lines for the cartridge relay."""
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import pwd
import stat
import time
import uuid


def default_path():
    state = os.environ.get("XDG_STATE_HOME")
    if not state:
        state = Path(pwd.getpwuid(os.getuid()).pw_dir) / ".local/state"
    return Path(state) / "vs-studio" / "remote.jsonl"


class DebugLog:
    def __init__(self, path):
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        fd = os.open(path, os.O_WRONLY | os.O_APPEND | os.O_CREAT | os.O_NOFOLLOW | os.O_NONBLOCK, 0o600)
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            os.close(fd)
            raise PermissionError("debug log must be a private regular file owned by the operator")
        self.file = os.fdopen(fd, "a", encoding="ascii")
        self.session = uuid.uuid4().hex
        self.sequence = 0

    def event(self, name, **fields):
        self.sequence += 1
        record = dict(utc=datetime.now(timezone.utc).isoformat(timespec="microseconds"),
                      mono_ns=time.monotonic_ns(), session=self.session, seq=self.sequence,
                      event=name, **fields)
        self.file.write(json.dumps(record, separators=(",", ":")) + "\n")
        self.file.flush()

    def close(self):
        self.file.close()


def describe(line):
    try:
        msg = json.loads(line)
    except (ValueError, UnicodeError, RecursionError):
        return {}
    if not isinstance(msg, dict):
        return {}
    if "diag" in msg:
        return {"channel": "pico", "message": msg}
    if "signal" in msg:
        return {"channel": "signal", "id": msg["signal"], "message": msg}
    detail = {"channel": "gem" if "gem" in msg else "studio",
              "id": msg.get("gem", msg.get("id")), "message": msg}
    # RC1 text carries the individual GEM commands and the guest acknowledgement.
    encoded = msg.get("cmd", msg.get("hex"))
    if isinstance(encoded, str) and encoded.startswith("52433120"):
        try:
            detail["rc1"] = bytes.fromhex(encoded).decode("ascii")
        except (UnicodeError, ValueError):
            return detail
    return detail


class DriveHistory:
    """Drain a sampled Pico history head. A new sample also retries a lost page."""
    def __init__(self):
        self.cursor = 0
        self.target = 0

    def request_after(self, sample):
        if sample["diag"] == 1:
            head = sample.get("drive_seq")
            if type(head) is not int or head < 0:
                return None
            if head < self.cursor:
                self.cursor = 0
            self.target = head
        elif sample["diag"] == 2:
            through = sample.get("through")
            if sample.get("after") != self.cursor or type(through) is not int or through <= self.cursor:
                return None
            self.cursor = through
        else:
            return None
        if self.cursor < self.target:
            return self.cursor
        return None
