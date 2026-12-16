"""Replay a Hatari operator log through the linked Cortex-M0 control functions."""
import argparse
import json
from pathlib import Path
import secrets

from unicorn.arm_const import (
    UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2,
    UC_ARM_REG_R3, UC_ARM_REG_SP,
)

from .check_arm_runtime import Firmware


def requests(path):
    """Keep the actual transmitted lines and the guest answers, by transaction ID."""
    sent, pairs = {}, {}
    with path.open() as stream:
        for line in stream:
            rec = json.loads(line)
            if rec.get("channel") not in ("studio", "gem"):
                continue
            token = rec.get("id")
            if rec["event"] == "wifi_tx":
                sent[token] = bytes.fromhex(rec["hex"])
            elif rec["event"] == "reply" and token in sent:
                answer = rec["message"]
                wire = sent.pop(token)
                req = json.loads(wire)
                if answer.get("result") != "ok":
                    continue
                if "cmd" in req:
                    name = bytes.fromhex(req["cmd"]).split(b"\r\n")[1].split()[0].decode("ascii")
                    reply = bytes.fromhex(answer["hex"])
                elif "op" in req:
                    name = req["op"]
                    if name == "K" and req.get("args") != [ord("+")]:
                        continue
                    reply = json.dumps(answer, separators=(",", ":")).encode("ascii") + b"\n"
                else:
                    continue
                pairs.setdefault(name, (wire, reply))
    needed = {"S", "A", "K", "T", "dclick", "crash"}
    if not needed <= pairs.keys():
        raise ValueError(f"incomplete operator log, missing {needed-pairs.keys()}")
    return pairs


class Cartridge:
    def __init__(self, elf):
        self.fw = fw = Firmware(elf)
        cpu = fw.cpu
        read = cpu.reg_read
        self.stores = []
        self.file = b""
        self.request = fw.symbols["__end__"]
        self.out = self.request + 512
        if self.out + 656 > fw.symbols["__rom_in_ram_start__"]:
            raise ValueError("input and output buffers overlap cartridge ROM")

        def copy():
            dest = read(UC_ARM_REG_R0)
            cpu.mem_write(dest, bytes(cpu.mem_read(read(UC_ARM_REG_R1), read(UC_ARM_REG_R2))))
            return dest

        def fill():
            dest = read(UC_ARM_REG_R0)
            cpu.mem_write(dest, bytes([read(UC_ARM_REG_R1) & 255]) * read(UC_ARM_REG_R2))
            return dest

        def divide():
            quotient, remainder = divmod(read(UC_ARM_REG_R0), read(UC_ARM_REG_R1))
            cpu.reg_write(UC_ARM_REG_R1, remainder)
            return quotient

        def write():
            self.stores.append(bytes(cpu.mem_read(read(UC_ARM_REG_R0), read(UC_ARM_REG_R1))))
            return 1

        def load(dest, capacity):
            if len(self.file) > capacity:
                raise ValueError("guest response does not fit")
            if self.file:
                cpu.mem_write(dest, self.file)
            return len(self.file)

        def gem_read():
            if any(read(r) for r in (UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2)):
                raise ValueError("expected only the GEM ACK file")
            n = int.from_bytes(cpu.mem_read(read(UC_ARM_REG_SP), 4), "little")
            return load(read(UC_ARM_REG_R3), n)

        # Only the SDK ROM, divider and SD card operations are modeled.
        fw.replace_service("__wrap_memcpy", copy)
        fw.replace_service("__wrap_memset", fill)
        fw.replace_service("__wrap___aeabi_uidiv", divide)
        fw.replace_service("gem_store", write)
        fw.replace_service("vs_write_request", write)
        fw.replace_service("gem_read", gem_read)
        fw.replace_service("vs_read_reply", lambda: load(read(UC_ARM_REG_R0), read(UC_ARM_REG_R1)))

    def invoke(self, pair, delta, expected):
        line, ack = pair
        request = json.loads(line)
        is_gem = "gem" in request
        token = request["gem" if is_gem else "id"]
        cmd = bytes.fromhex(request["cmd"]) if is_gem else line
        function = "gem_line" if is_gem else "vs_bridge_line"
        size = 640 if is_gem else 400
        cpu = self.fw.cpu
        canary = secrets.token_bytes(16)
        cpu.mem_write(self.out + size, canary)
        cpu.mem_write(self.request, line)
        sp = cpu.reg_read(UC_ARM_REG_SP)
        stop = 0x101ffff0
        cpu.reg_write(UC_ARM_REG_LR, stop | 1)
        cpu.reg_write(UC_ARM_REG_R0, self.request)
        cpu.reg_write(UC_ARM_REG_R1, len(line))
        cpu.reg_write(UC_ARM_REG_R2, (0xffffff00+delta) & 0xffffffff)
        cpu.reg_write(UC_ARM_REG_R3, self.out)
        before = len(self.stores)
        cpu.emu_start(self.fw.symbols[function] | 1, stop, count=250000)
        n = cpu.reg_read(UC_ARM_REG_R0)
        if cpu.reg_read(UC_ARM_REG_PC) != stop or cpu.reg_read(UC_ARM_REG_SP) != sp:
            raise RuntimeError(f"{function} did not return to the caller")
        if n > size or cpu.mem_read(self.out + size, 16) != canary:
            raise ValueError(f"{function} exceeded its reply buffer")
        writes = self.stores[before:]
        if expected == "new":
            if writes != [cmd] or n:
                raise ValueError(f"new command was not stored exactly once, writes={len(writes)}, n={n}")
            return
        response = bytes(cpu.mem_read(self.out, n))
        decoded = json.loads(response) if n else {}
        if writes or decoded.get("result") != expected or decoded.get("gem" if is_gem else "id") != token:
            raise ValueError(f"{function} expected {expected}, writes={len(writes)}, result={decoded.get('result')}")
        if expected == "ok" and (bytes.fromhex(decoded["hex"]) if is_gem else response) != ack:
            raise ValueError("acknowledgement changed")


def check(elf, log):
    pair = requests(log)
    for old, new in (("dclick", "crash"), ("K", "S")):
        cart = Cartridge(elf)
        cart.invoke(pair[old], 0, "new")
        cart.file = pair[old][1]
        cart.invoke(pair[old], 100, "ok")
        cart.invoke(pair[new], 200, "new")
        cart.file = pair[new][1]
        cart.invoke(pair[new], 300, "ok")
        cart.invoke(pair[old], 400, "retired")
        print(f"PASS linked {old} after {new}, no second store")
    cart = Cartridge(elf)
    cart.invoke(pair["A"], 0, "new")
    cart.file = pair["K"][1]
    cart.invoke(pair["S"], 20, "in-use")
    cart.file = pair["A"][1][:-1]
    cart.invoke(pair["S"], 30, "in-use")
    cart.file = pair["A"][1]
    cart.invoke(pair["T"], 40, "in-use")
    cart.invoke(pair["S"], 60, "new")
    cart.file = pair["S"][1]
    cart.invoke(pair["K"], 1000, "in-use")
    cart.invoke(pair["A"], 1200, "ok")
    cart.invoke(pair["S"], 1500, "ok")
    print("PASS linked Studio recovery across timer wrap, incomplete and unrelated answers rejected")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("relay_log", type=Path, help="relay.jsonl from a network_cycle --studio-midi run")
    args = parser.parse_args()
    check(args.elf, args.relay_log)
