"""Leave real requests uncollected and warm-reset only the emulated ST."""
import argparse
import json
import os
from pathlib import Path
import secrets

from ..gem_control import Desktop
from ..ports import replies
from .gem_cycle import hatari_command, sample
from .private_guest import boot
from .test_supervision import wait_for


def wire(request):
    return json.dumps(request, separators=(",", ":")).encode("ascii") + b"\n"


def retired(port, request):
    name = "gem" if "gem" in request else "id"
    for result in replies(port, wire(request), 3, .35, 640):
        if result.get(name) == request[name]:
            if result.get("result") != "retired":
                raise ValueError(f"pre-reset request returned {result.get('result')}")
            return
    raise TimeoutError("old request got no retirement receipt")


def run(args):
    def check_volume(root):
        if not (root / "GEMCTL.ACC").is_file():
            raise ValueError("missing GEM Remote on the private boot drive")

    with boot(args, check_volume) as (usb, wifi, remote):
        def status():
            return sample(usb, {"diag": 1})

        first = Desktop(usb, remote).send(["hello"])[1]
        session = secrets.token_hex(4)
        seq = secrets.randbelow(999999999) + 1
        batch = remote.make_batch(session, seq, ["wait 500", "move 407 117"])
        motion = {"gem": session + f"{seq:08x}", "cmd": batch.hex()}
        key = {"v": 1, "id": secrets.token_hex(8), "op": "K", "args": [ord("2")]}
        wifi.sendall(wire(key))
        if os.write(usb, wire(motion)) != len(wire(motion)):
            raise OSError("short USB request")

        def pending():
            m = status()
            if (m["gem"]["id"] == motion["gem"] and m["studio"]["id"] == key["id"]
                    and m["gem"]["pending"] and m["studio"]["pending"]):
                return m
            return None

        start = wait_for(pending, 3, "requests never pending on both mailboxes")
        hatari_command(args.work / "hatari.fifo", "hatari-shortcut warmreset")
        history = start["drive_seq"]

        def resetting():
            nonlocal history
            page = sample(usb, {"diag": 2, "after": history})
            if page["lost"] or page["through"] < history:
                raise ValueError("drive log discontinuity across guest reset")
            history = page["through"]
            if any(cmd == 0x400 for _, cmd in page["calls"]):
                return status()
            return None

        reset = wait_for(resetting, 25, "no GEMDRIVE reset")
        if reset["ms"] <= start["ms"] or reset["ms"] - start["ms"] >= 20000:
            raise ValueError("could not distinguish a warm reset from request timeout")

        def ready():
            m = status()
            if m["gem"]["polls"]["opens"] > reset["gem"]["polls"]["opens"] + 4:
                return m
            return None

        resume = wait_for(ready, 50, "GEM did not resume polling")
        data = {"start": start, "reset": reset, "resume": resume}
        (args.work / "resets.json").write_text(json.dumps(data, indent=2) + "\n")
        if any(reset[name]["pending"] for name in ("studio", "gem")):
            raise ValueError("pending request survived guest reset")
        if resume["gem"]["polls"]["while_pending"] != reset["gem"]["polls"]["while_pending"]:
            raise ValueError("new GEM instance received an old action")
        for port in (usb, wifi):
            for msg in (motion, key):
                retired(port, msg)
        after = status()
        if any(after[n]["stored"] != start[n]["stored"] for n in ("gem", "studio")):
            raise ValueError("retired command was stored again")
        result = Desktop(wifi, remote).send(["hello"])[1]
        if any(result[k] != first[k] for k in ("x", "y", "rez", "version")):
            raise ValueError(f"desktop changed after a guest reset: {result}")
        if Desktop(usb, remote).send(["crash"])[1]["crash"]["present"]:
            raise ValueError("saved TOS exception after guest reset")
        print("PASS guest-only reset, pending GEM and Studio inputs cancelled, both links rejected",
              "late copies, fresh desktop and no TOS fault")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    run(parser.parse_args())
