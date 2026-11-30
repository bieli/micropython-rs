#!/usr/bin/env python3
"""Runs the XIAO nRF54LM20A firmware in an emulator (Unicorn's Cortex-M33),
with models of the registers it touches, and talks to its REPL: a smoke
test for a port that has no board yet.

    make emulate
    python3 tools/emulate.py --check target/micropython-nrf54lm20.bin

What runs as on the chip: cortex-m-rt's reset code from the image at 0,
the Rust code, the interpreter; TIMER20 (1 MHz from wall-clock time:
CAPTURE[1] -> CC[1], COMPARE[0] at its wraps) and UARTE20 with EasyDMA as
nrf-pac's register map has it: a DMA.RX transfer latches DMA.RX.PTR at its
start (EVENTS_DMA.RX.READY), each byte is written to that buffer and ends
the transfer (EVENTS_DMA.RX.END), the DMA_RX_END_DMA_RX_START shortcut
(SHORTS bit 5) starts the next one; DMA.TX reads MAXCNT bytes at PTR from
RAM. The interrupts (SERIAL20, 198; TIMER20, 202) are taken through the
firmware's vector table: Unicorn has no NVIC, so between slices the
emulator saves the CPU's registers and calls the handler, honouring
PRIMASK, NVIC_ISER and INTEN. GPIO (OUT, OUTSET, OUTCLR; IN reads OUT),
RESETREAS (0: a power on), the PLL's CURRENTFREQ (128 MHz), FICR's
DEVICEID.

Not modelled: the clocks and oscillators, the pins' electrical side, the
SAMD11 bridge. Needs `pip install unicorn` (2.x).
"""

import argparse
import os
import struct
import sys
import time

try:
    from unicorn import Uc, UcError, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_PROT_ALL
    from unicorn.arm_const import (
        UC_CPU_ARM_CORTEX_M33, UC_ARM_REG_PC, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PRIMASK,
        UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
        UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
        UC_ARM_REG_R12, UC_ARM_REG_XPSR,
    )
except ImportError:
    sys.exit("tools/emulate.py needs Unicorn 2: pip install unicorn")

HERE = os.path.dirname(os.path.abspath(__file__))
RAM, RAM_SIZE = 0x2000_0000, 0x8_0000
FICR = 0x00FF_C000
UARTE = 0x500C_6000
TIMER = 0x500C_A000
SERIAL20, TIMER20 = 198, 202
RETURN_MAGIC = 0x001F_C000              # past the image, in the RRAM: a `b .`
SAVED = [UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
         UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
         UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_XPSR]

# UARTE20 (offsets from nrf-pac's register map)
TASKS_RX_START, TASKS_TX_START = 0x028, 0x050
EV_RX_END, EV_RX_READY, EV_TX_END = 0x14C, 0x150, 0x168
SHORTS, INTEN, INTENSET, INTENCLR = 0x200, 0x300, 0x304, 0x308
RX_PTR, RX_MAXCNT, TX_PTR, TX_MAXCNT = 0x704, 0x708, 0x73C, 0x740
INT_RXEND, INT_RXREADY = 1 << 19, 1 << 20


class Chip:
    def __init__(self, image):
        uc = self.uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        uc.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
        uc.mem_map(0, 2 * 1024 * 1024, UC_PROT_ALL)
        uc.mem_map(FICR, 0x1000, UC_PROT_ALL)
        uc.mem_map(RAM, RAM_SIZE, UC_PROT_ALL)
        uc.mem_write(0, image)
        uc.mem_write(RETURN_MAGIC, b"\xfe\xe7")
        uc.mem_write(FICR + 0x304, struct.pack("<2I", 0x0403_0201, 0x0807_0605))  # DEVICEID
        self.regs = {}
        self.out = bytearray()
        self.inbox = bytearray()
        self.rx_active = False
        self.rx_latched = 0
        self.t0 = time.perf_counter()
        self.wraps_seen = 0
        self.irqs = {"SERIAL20": 0, "TIMER20": 0}
        self.reset_asked = False
        uc.mmio_map(0x5000_0000, 0x0020_0000, self.p_read, None, self.p_write, None)
        uc.mmio_map(0xE000_0000, 0x0010_0000, self.ppb_read, None, self.ppb_write, None)
        sp, pc = struct.unpack("<2I", image[:8])
        uc.reg_write(UC_ARM_REG_SP, sp)
        uc.reg_write(UC_ARM_REG_PC, pc)

    def us(self):
        return int((time.perf_counter() - self.t0) * 1_000_000)

    def reg(self, a):
        return self.regs.get(a, 0)

    # ---- the secure APB peripherals ----

    def p_read(self, uc, off, size, _):
        a = 0x5000_0000 + off
        if a == 0x5010_E600:                # RESET.RESETREAS: none (a power on)
            return 0
        if a == 0x5012_0804:                # OSCILLATORS.PLL.CURRENTFREQ: 128 MHz
            return 1
        if a in (0x500D_820C, 0x5010_A00C, 0x500D_860C, 0x5005_040C):  # Pn.IN: what OUT drives
            return self.reg(a - 0xC)
        return self.reg(a)

    def p_write(self, uc, off, size, value, _):
        a = 0x5000_0000 + off
        # GPIO OUTSET/OUTCLR on P0-P3
        for port in (0x5010_A000, 0x500D_8200, 0x5005_0400, 0x500D_8600):
            if a == port + 4:
                self.regs[port] = self.reg(port) | value
                return
            if a == port + 8:
                self.regs[port] = self.reg(port) & ~value
                return
        if a == UARTE + INTENSET:
            self.regs[UARTE + INTEN] = self.reg(UARTE + INTEN) | value
            return
        if a == UARTE + INTENCLR:
            self.regs[UARTE + INTEN] = self.reg(UARTE + INTEN) & ~value
            return
        if a == UARTE + TASKS_RX_START and value:
            self.rx_start()
            return
        if a == UARTE + TASKS_TX_START and value:
            ptr, n = self.reg(UARTE + TX_PTR), self.reg(UARTE + TX_MAXCNT) & 0xFFFF
            self.out += bytes(uc.mem_read(ptr, n))
            self.regs[UARTE + EV_TX_END] = 1
            return
        if a == TIMER + 0x40 + 4:           # TASKS_CAPTURE[1]: CC[1] = the counter
            self.regs[TIMER + 0x540 + 4] = self.us() & 0xFFFF_FFFF
            return
        self.regs[a] = value

    def rx_start(self):
        """A DMA.RX transfer starts: PTR latched, READY."""
        self.rx_active = True
        self.rx_latched = self.reg(UARTE + RX_PTR)
        self.regs[UARTE + EV_RX_READY] = 1

    def rx_byte(self, b):
        """A byte arrives: into the latched buffer; END; the shortcut restarts."""
        if not self.rx_active:
            return False
        self.uc.mem_write(self.rx_latched, bytes([b]))
        self.regs[UARTE + EV_RX_END] = 1
        self.rx_active = False
        if self.reg(UARTE + SHORTS) & 1 << 5:
            self.rx_start()
        return True

    # ---- the core's PPB ----

    def ppb_read(self, uc, off, size, _):
        return self.regs.get(("ppb", off), 0)

    def ppb_write(self, uc, off, size, value, _):
        a = 0xE000_0000 + off
        if a == 0xE000_ED0C and value >> 16 == 0x05FA and value & 4:
            self.reset_asked = True
            uc.emu_stop()
            return
        if 0xE000_E100 <= a < 0xE000_E140:
            k = ("ppb", off)
            self.regs[k] = self.regs.get(k, 0) | value
            return
        if 0xE000_E180 <= a < 0xE000_E1C0:
            k = ("ppb", off - 0x80)
            self.regs[k] = self.regs.get(k, 0) & ~value
            return
        self.regs[("ppb", off)] = value

    # ---- interrupts ----

    def enabled(self, irq):
        return self.regs.get(("ppb", 0xE100 + 4 * (irq // 32)), 0) >> (irq % 32) & 1

    def call_handler(self, irq, name):
        uc = self.uc
        if uc.reg_read(UC_ARM_REG_PRIMASK) & 1 or not self.enabled(irq):
            return False
        vtor = self.regs.get(("ppb", 0xED08), 0)
        handler, = struct.unpack("<I", uc.mem_read(vtor + 4 * (16 + irq), 4))
        saved = [uc.reg_read(r) for r in SAVED]
        uc.reg_write(UC_ARM_REG_SP, (saved[13] - 0x40) & ~7)
        uc.reg_write(UC_ARM_REG_LR, RETURN_MAGIC | 1)
        try:
            uc.emu_start(handler, RETURN_MAGIC, count=200_000)
        except UcError as e:
            raise SystemExit(f"{name} handler at {handler:#010x} stopped: {e}")
        for r, v in zip(SAVED, saved):
            uc.reg_write(r, v)
        self.irqs[name] += 1
        return True

    def uarte_pending(self):
        inten = self.reg(UARTE + INTEN)
        return (self.reg(UARTE + EV_RX_END) and inten & INT_RXEND) or \
            (self.reg(UARTE + EV_RX_READY) and inten & INT_RXREADY)

    def run(self, seconds):
        end = time.perf_counter() + seconds
        while time.perf_counter() < end and not self.reset_asked:
            # TIMER20's wrap: COMPARE[0], its interrupt if enabled
            wraps = self.us() >> 32
            if wraps > self.wraps_seen and self.reg(TIMER + 0x304) & 1 << 16:
                self.wraps_seen = wraps
                self.regs[TIMER + 0x140] = 1
                self.call_handler(TIMER20, "TIMER20")
            # A received byte (one at a time, as the line delivers them)
            if self.inbox and not self.uarte_pending() and self.rx_byte(self.inbox[0]):
                self.inbox.pop(0)
            if self.uarte_pending():
                self.call_handler(SERIAL20, "SERIAL20")
            pc = self.uc.reg_read(UC_ARM_REG_PC)
            try:
                self.uc.emu_start(pc | 1, 0xFFFF_FFFF, count=20_000)
            except UcError as e:
                pc = self.uc.reg_read(UC_ARM_REG_PC)
                raise SystemExit(f"emulation stopped at pc {pc:#010x}: {e}")

    def type(self, text):
        self.inbox += text.encode()

    def until(self, marker, timeout=20.0):
        start = len(self.out)
        end = time.perf_counter() + timeout
        while marker.encode() not in self.out[start:] and time.perf_counter() < end and not self.reset_asked:
            self.run(0.05)
        return self.out[start:].decode("utf-8", "replace")


CHECKS = [
    ("print(6 * 7)\r", "42"),
    ("import machine, time\r", ">>>"),
    ("print(machine.freq())\r", "128000000"),
    ("i = machine.lscpu(); print(i['Model name'], i['Device ID'])\r", "nRF54LM20A 0807060504030201"),
    ("print(machine.unique_id())\r", "b'\\x01\\x02\\x03\\x04\\x05\\x06\\x07\\x08'"),
    ("print(machine.reset_cause() == machine.PWRON_RESET)\r", "True"),
    ("t = time.ticks_ms(); time.sleep_ms(200); print(150 <= time.ticks_diff(time.ticks_ms(), t) < 400)\r", "True"),
    ("print(1.5 * 2, '%.2f' % (2 / 3))\r", "3.0 0.67"),
    ("machine.Pin(43, machine.Pin.OUT)\r", "ValueError"),
    ("p = machine.Pin(D0, machine.Pin.OUT); p.value(1); print(p.value()); p.value(0); print(p.value())\r", "1\r\n0"),
    ("led = machine.Pin(RED, machine.Pin.OUT); led.value(0); print(led.value())\r", "0"),
    ("print('x' * 200)\r", "x" * 200),
    ("def f(n): return 1 if n < 2 else n * f(n - 1)\r\r", ">>>"),
    ("print(f(6))\r", "720"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin", nargs="?", default=os.path.join(HERE, "..", "target", "micropython-nrf54lm20.bin"))
    p.add_argument("--send", action="append", default=[], help="a line to type at the REPL (repeatable)")
    p.add_argument("--check", action="store_true", help="run the built-in checks; exit 1 on a failure")
    args = p.parse_args()

    chip = Chip(open(args.bin, "rb").read())
    banner = chip.until(">>> ", timeout=30)
    print(banner, end="")
    if ">>> " not in banner:
        print("\n[emulate] FAIL: no REPL prompt")
        return 1
    failed = 0
    if args.check:
        for line, want in CHECKS:
            chip.type(line)
            out = chip.until(">>> ")
            ok = want in out
            failed += not ok
            print(out, end="")
            if not ok:
                print(f"\n[emulate] FAIL: wanted {want!r}")
        chip.type("while True: pass\r\r")
        chip.run(1.0)
        chip.type("\x03")
        out = chip.until(">>> ", timeout=10)
        print(out, end="")
        if "KeyboardInterrupt" not in out:
            failed += 1
            print("\n[emulate] FAIL: Ctrl-C didn't stop `while True: pass`")
        print(f"\n[emulate] interrupts taken: SERIAL20 {chip.irqs['SERIAL20']}, TIMER20 {chip.irqs['TIMER20']}; "
              f"{len(CHECKS) + 1 - failed}/{len(CHECKS) + 1} checks passed")
    for line in args.send:
        chip.type(line + "\r")
        print(chip.until(">>> "), end="")
    print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
