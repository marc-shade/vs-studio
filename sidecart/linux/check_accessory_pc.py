"""Compare a retained user-mode TOS fault with an independent Hatari register trace."""
import argparse
import json
from pathlib import Path
import re
import struct

from PIL import Image

from ..control import transact, wait_ready
from ..gem_control import Desktop
from .check_tos_exits import add_programs, observe
from .gem_cycle import hatari_command, sample, video_frame
from .network_cycle import wait_for_picture
from .private_guest import boot
from .test_supervision import wait_for


def frame(path):
    data = path.read_bytes()
    if len(data) != 108 or data[:4] != bytes.fromhex("12345678") or data[68] != 4:
        raise ValueError("expected a retained 108-byte illegal instruction record")
    usp, sr, pc = struct.unpack_from(">IHI", data, 72)
    if sr & 0x2000 or pc & 1:
        raise ValueError("expected an aligned user-mode PC")
    # TOS saves the supervisor A7. The interrupted user SP is a separate field.
    regs = {f"{bank}{i}": struct.unpack_from(">I", data, start + 4*i)[0]
            for bank, start, length in (("D", 4, 8), ("A", 36, 7)) for i in range(length)}
    return dict(regs, USP=usp, SR=sr, PC=pc)


def send(desk, codec, token, command):
    if not re.fullmatch("[0-9a-f]{16}", token) or not 0 < int(token[8:], 16) <= 999999999:
        raise ValueError("expected an RC1 request ID from the incident")
    session, seq = token[:8], int(token[8:], 16)
    data = codec.make_batch(session, seq, [command])
    ack = codec.parse_ack(desk.exchange({"gem": token, "cmd": data.hex()}))
    if not ack or (ack["session"], ack["seq"], ack["ok"]) != (session, seq, True):
        raise ValueError(f"wrong acknowledgement for {command}")
    return ack


def registers(log, pc):
    text = log.read_text(errors="replace")
    blocks = re.findall(r"  D0 [0-9a-fA-F]{8}.*?\n[0-9a-fA-F]{8} [^\n]+", text, re.S)
    for block in reversed(blocks):
        address = int(block.splitlines()[-1][:8], 16)
        if address == pc:
            regs = {k: int(v, 16) for k, v in re.findall(
                    r"\b([DA][0-7]|USP|SR)[= ]+([0-9A-Fa-f]{4,8})\b", block)}
            return dict(regs, PC=pc)
    return None


def run(args):
    work = args.work
    fifo = work / "hatari.fifo"
    target = frame(args.record)
    pc = target["PC"]
    if target["A2"] != int(args.crash_id[8:], 16):
        raise ValueError("the recorded A2 does not match the RC1 sequence")

    def prepare(root):
        if args.bus_error:
            add_programs(root)

    with boot(args, prepare) as (usb, net, codec):
        desktop = Desktop(usb, codec)
        if desktop.send(["crash"])[1]["crash"]["present"]:
            raise ValueError("expected a clean guest at boot")
        with Image.open(args.reference) as root, Image.open(args.studio_reference) as studio:
            folder = root.crop((135, 119, 383, 128))
            program = studio.crop((355, 71, 422, 80))
        desktop.send(["dclick 34 120"])
        _, (x, y) = wait_for_picture(fifo, work, folder)
        desktop.send([f"dclick {x+306} {y-17}"])
        _, (x, y) = wait_for_picture(fifo, work, program)
        # CRASHVW, VSTUDIO.PRG, VSTUDIO.RSC, then XBUS.PRG.
        column = 34 + 2*72 if args.bus_error else 34
        send(desktop, codec, args.launch_id, f"dclick {x+column} {y-17}")
        if args.bus_error:
            bus_record = observe(fifo, work, 2)
        else:
            if wait_ready(net)["page"] != "Tracks":
                raise ValueError("Studio failed to reach Tracks")
            if transact(net, "K", [ord("q")], 6).get("prompt") == "exit":
                transact(net, "K", [ord("y")], 6)
        wait_for_picture(fifo, work, program)
        if args.idle_polls:
            def polls():
                return sample(usb, {"diag": 1})["gem"]["polls"]["opens"]

            start = polls()
            wait_for(lambda: polls() >= start + args.idle_polls,
                     10 + args.idle_polls, "accessory went idle before the comparison")
        # Read only in the isolated emulator. No reads through a saved PC
        # are performed by the physical cartridge or Atari.
        (work / "at-pc.ini").write_text("savebin at-pc.bin $0 $40000\ncpureg\n")
        hatari_command(fifo, f"hatari-debug b pc = #{pc} :trace :once :file at-pc.ini")
        video_frame(fifo, work).save(work / "before-read.png")
        ack = send(desktop, codec, args.crash_id, "crash")["crash"]
        if args.bus_error:
            if bytes.fromhex(ack["raw_hex"]) != bus_record:
                raise ValueError("the first exception was replaced")
        elif ack != {"present": False}:
            raise ValueError("saved exception after a normal exit")
        observed = wait_for(lambda: registers(work / "hatari.log", pc), 3,
                            "guest did not reach the saved PC")
        ram = (work / "at-pc.bin").read_bytes()
        acc = (work / "sd/hd/GEMCTL.ACC").read_bytes()
        code = acc[28:28+int.from_bytes(acc[2:6], "big")]
        base = ram.find(code)
        if not code or ram.count(code) != 1 or not base <= pc < base+len(code):
            raise ValueError("the saved PC is outside the matching GEMCTL text")
        diff = {key: [value, observed.get(key)] for key, value in target.items()
                if observed.get(key) != value}
        result = dict(base=base, offset=pc-base, instruction=ram[pc:pc+4].hex(),
                      captured=target, emulated=observed, differences=diff,
                      prior_exception=ack.get("present"))
        (work / "comparison.json").write_text(json.dumps(result, indent=2)+"\n")
        if diff:
            raise ValueError(f"register differences (physical, emulated): {diff}")
        print(f"PASS matching registers and SR at PC {pc:#x}, accessory offset {pc-base:#x},",
              f"guest bytes {ram[pc:pc+4].hex()}, crash reply returned")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("hatari", "tos", "disk", "bench", "drive", "firmware", "seed", "work",
                 "reference", "studio-reference", "record"):
        parser.add_argument("--" + name, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--launch-id", required=True)
    parser.add_argument("--crash-id", required=True)
    parser.add_argument("--idle-polls", type=int, default=0,
                        help="wait for this many additional GEM polls after the directory redraw")
    parser.add_argument("--bus-error", action="store_true",
                        help="open the private emulator's bus error test instead of Studio")
    run(parser.parse_args())
