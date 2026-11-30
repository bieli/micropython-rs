#!/usr/bin/env python3
"""Runs the XIAO STM32C5 firmware in an emulator (Unicorn's Cortex-M33),
with models of the registers it touches, and talks to its REPL: a smoke
test for a port that has no board yet, CAN included.

    python3 tools/emulate.py                      # target/micropython-stm32c5.bin
    python3 tools/emulate.py --send "print(6 * 7)" ...
    python3 tools/emulate.py --check              # the built-in checks (CI)

What runs as on the chip: cortex-m-rt's reset code (VTOR, the FPU, .data,
.bss) from the image at 0x08008000, the Rust code, the interpreter, the
console (USART1's ISR, TDR, RDR) and the FDCAN driver against a model of
FDCAN1/FDCAN2 and their message RAM (SRAMCAN), as ST's header and HAL
define them: Tx queue (TXFQS, TXBAR, TXBRP, TXBCR), Rx FIFO 0 (RXF0S,
RXF0A), the elements' layout. In the loopback modes (TEST.LBCK) a queued
frame comes back into Rx FIFO 0; in normal mode it stays pending, as on a
bus with no other node to ACK it.

Interrupts: Unicorn has no NVIC, so between slices of instructions the
emulator does what the core would: it saves the CPU's registers and calls
the handler from the firmware's vector table (VTOR + 4 * (16 + n)) as a
function, then restores them. SysTick (every millisecond of wall-clock
time) and USART1 (51, one per received byte) are taken when enabled
(SysTick's TICKINT, NVIC_ISER) and PRIMASK is clear.

Not modelled: the clock tree (RCC just stores values), the pins (IDR reads
ODR), CAN bit timing on a wire. Needs `pip install unicorn` (2.x).
"""

import argparse
import os
import struct
import sys
import time

try:
    from unicorn import Uc, UcError, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_PROT_ALL
    from unicorn import UC_CTL_CPU_MODEL  # noqa: F401
    from unicorn.arm_const import (
        UC_CPU_ARM_CORTEX_M33, UC_ARM_REG_PC, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PRIMASK,
        UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
        UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
        UC_ARM_REG_R12, UC_ARM_REG_XPSR, UC_ARM_REG_CONTROL,
    )
except ImportError:
    sys.exit("tools/emulate.py needs Unicorn 2: pip install unicorn")

HERE = os.path.dirname(os.path.abspath(__file__))
APP = 0x0800_8000
SYSMEM = 0x08FF_F000        # UID (0x08FFF800), flash size (0x08FFF80C)
RAM, RAM_SIZE = 0x2000_0000, 256 * 1024
HZ = 48_000_000
USART1 = 0x4001_3800
FDCAN = (0x4000_A400, 0x4000_A800)
SRAMCAN, CAN_RAM = 0x4000_AC00, 0x350
RF0SA, TFQSA, ELEM = 0xB0, 0x278, 72
RETURN_MAGIC = 0x0800_7F00  # in the bootloader's flash (unused here): a `bx` target
SAVED = [UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
         UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
         UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_XPSR]


class FdcanModel:
    """One FDCAN instance: its registers and the frames' path."""

    def __init__(self, chip, ram):
        self.chip, self.ram = chip, ram
        self.regs = {}
        self.tx_put = 0
        self.pending = 0            # TXBRP
        self.rx = []                # Rx FIFO 0: element indices in order
        self.rx_put = 0
        self.lost = 0
        self.sent = []              # frames that left (for the log)

    def read(self, off):
        if off == 0x0C4:            # TXFQS: free level, put index, full
            free = 3 - bin(self.pending).count("1")
            full = free == 0
            return free | (self.tx_put << 16) | (int(full) << 21)
        if off == 0x0C8:
            return self.pending
        if off == 0x090:            # RXF0S: fill, get, put, full, lost
            get = self.rx[0] if self.rx else 0
            return len(self.rx) | get << 8 | self.rx_put << 16 | (int(len(self.rx) == 3) << 24) \
                | (int(self.lost > 0) << 25)
        if off == 0x044:            # PSR: LEC 7 (no change), error active
            return 0x7
        if off == 0x040:            # ECR
            return 0
        return self.regs.get(off, 0)

    def write(self, off, v):
        if off == 0x0CC:            # TXBAR: the frames go
            for idx in range(3):
                if v >> idx & 1:
                    self.transmit(idx)
            return
        if off == 0x0D0:            # TXBCR: cancelled
            self.pending &= ~v
            return
        if off == 0x094:            # RXF0A: the get index acknowledged
            if self.rx and self.rx[0] == v:
                self.rx.pop(0)
            return
        if off == 0x050:            # IR: write 1 to clear
            self.regs[off] = self.regs.get(off, 0) & ~v
            if v & 1 << 2:
                self.lost = 0
            return
        if off == 0x018 and not v & 1 and self.regs.get(off, 0) & 1:
            self.tx_put, self.pending, self.rx, self.rx_put = 0, 0, [], 0
        self.regs[off] = v

    def transmit(self, idx):
        uc = self.chip.uc
        e = self.ram + TFQSA + idx * ELEM
        words = struct.unpack("<18I", uc.mem_read(e, ELEM))
        self.tx_put = (idx + 1) % 3
        loopback = self.regs.get(0x018, 0) & 1 << 7 and self.regs.get(0x010, 0) & 1 << 4
        self.sent.append(words[:2])
        if not loopback:
            self.pending |= 1 << idx  # nobody ACKs it: it stays pending
            return
        if len(self.rx) == 3:
            self.lost += 1
            return
        t0, t1 = words[0], words[1]
        r1 = (t1 & 0x003F_0000) | 1 << 31  # DLC, BRS, FDF; ANMF (no filter matched)
        out = struct.pack("<2I", t0 & 0xFFFF_FFFF, r1) + struct.pack("<16I", *words[2:])
        uc.mem_write(self.ram + RF0SA + self.rx_put * ELEM, out)
        self.rx.append(self.rx_put)
        self.rx_put = (self.rx_put + 1) % 3


class Chip:
    def __init__(self, image):
        uc = self.uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        uc.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
        uc.mem_map(0x0800_0000, 1024 * 1024, UC_PROT_ALL)
        uc.mem_map(SYSMEM, 0x1000, UC_PROT_ALL)
        uc.mem_map(RAM, RAM_SIZE, UC_PROT_ALL)
        uc.mem_write(APP, image)
        uc.mem_write(SYSMEM + 0x800, bytes(range(0x10, 0x1C)) + struct.pack("<H", 1024))
        # `bx lr` to RETURN_MAGIC ends a handler's call: a `b .` there
        uc.mem_write(RETURN_MAGIC, b"\xfe\xe7")
        self.regs = {}
        self.out = bytearray()
        self.inbox = bytearray()
        self.rx = None
        self.t0 = time.perf_counter()
        self.ticks_taken = 0
        self.irqs = {"SysTick": 0, "USART1": 0}
        self.cans = [FdcanModel(self, SRAMCAN), FdcanModel(self, SRAMCAN + CAN_RAM)]
        self.reset_asked = False
        uc.mmio_map(0x4000_0000, 0x0010_0000, self.apb_read, None, self.apb_write, None)
        uc.mmio_map(0x4200_0000, 0x0010_0000, self.plain_read, None, self.plain_write, None)
        uc.mmio_map(0x4400_0000, 0x0010_0000, self.ahb3_read, None, self.plain_write, None)
        uc.mmio_map(0xE000_0000, 0x0010_0000, self.ppb_read, None, self.ppb_write, None)
        sp, pc = struct.unpack("<2I", image[:8])
        uc.reg_write(UC_ARM_REG_SP, sp)
        uc.reg_write(UC_ARM_REG_PC, pc)

    # ---- the registers ----

    def plain_read(self, uc, off, size, _):
        return self.regs.get(("p", off), 0)

    def plain_write(self, uc, off, size, value, _):
        self.regs[("p", off)] = value

    def ahb3_read(self, uc, off, size, _):
        a = 0x4400_0000 + off
        if a == 0x4402_0CF4:        # RCC_RSR: BOR + PIN, a power on
            return 0x0C00_0000
        if a == 0x4402_4000:        # DBGMCU_IDCODE: unknown on the emulator
            return 0x1000_0000
        if a == 0x4402_0C00:        # RCC_CR1: every oscillator ready
            return 0xFFFF_FFFF
        return self.regs.get(("p", 0x0200_0000 + off), 0)  # the GPIO's keys are separate

    def apb_read(self, uc, off, size, _):
        a = 0x4000_0000 + off
        for model, base in zip(self.cans, FDCAN):
            if base <= a < base + 0x100:
                return model.read(a - base)
        if a == USART1 + 0x1C:      # ISR: TXE, TC, RXNE when a byte waits
            return 0xC0 | (0x20 if self.rx is not None else 0)
        if a == USART1 + 0x24:      # RDR
            b, self.rx = self.rx, None
            return b if b is not None else 0
        return self.regs.get(("a", off), 0)

    def apb_write(self, uc, off, size, value, _):
        a = 0x4000_0000 + off
        for model, base in zip(self.cans, FDCAN):
            if base <= a < base + 0x100:
                model.write(a - base, value)
                return
        if a == USART1 + 0x28:      # TDR
            self.out.append(value & 0xFF)
            return
        self.regs[("a", off)] = value

    def cycles(self):
        return int((time.perf_counter() - self.t0) * HZ)

    def ppb_read(self, uc, off, size, _):
        a = 0xE000_0000 + off
        if a == 0xE000_E018:        # SYST_CVR: counting down
            rvr = self.regs.get(("s", 0xE000_E014), 0) + 1
            return rvr - 1 - self.cycles() % rvr if rvr > 1 else 0
        return self.regs.get(("s", a), 0)

    def ppb_write(self, uc, off, size, value, _):
        a = 0xE000_0000 + off
        if a == 0xE000_ED0C and value >> 16 == 0x05FA and value & 4:  # AIRCR SYSRESETREQ
            self.reset_asked = True
            uc.emu_stop()
            return
        if 0xE000_E100 <= a < 0xE000_E120:     # NVIC_ISER: set
            self.regs[("s", a)] = self.regs.get(("s", a), 0) | value
            return
        if 0xE000_E180 <= a < 0xE000_E1A0:     # NVIC_ICER: clear the ISER bits
            k = ("s", a - 0x80)
            self.regs[k] = self.regs.get(k, 0) & ~value
            return
        self.regs[("s", a)] = value

    # ---- interrupts, the emulator's way ----

    def enabled(self, irq):
        word = self.regs.get(("s", 0xE000_E100 + 4 * (irq // 32)), 0)
        return word >> (irq % 32) & 1

    def call_handler(self, entry, name):
        uc = self.uc
        if uc.reg_read(UC_ARM_REG_PRIMASK) & 1:
            return False
        vtor = self.regs.get(("s", 0xE000_ED08), APP)
        handler, = struct.unpack("<I", uc.mem_read(vtor + 4 * entry, 4))
        saved = [uc.reg_read(r) for r in SAVED]
        sp = (saved[13] - 0x40) & ~7
        uc.reg_write(UC_ARM_REG_SP, sp)
        uc.reg_write(UC_ARM_REG_LR, RETURN_MAGIC | 1)
        try:
            uc.emu_start(handler, RETURN_MAGIC, count=200_000)
        except UcError as e:
            raise SystemExit(f"{name} handler at {handler:#010x} stopped: {e}")
        for r, v in zip(SAVED, saved):
            uc.reg_write(r, v)
        self.irqs[name] += 1
        return True

    def run(self, seconds):
        end = time.perf_counter() + seconds
        while time.perf_counter() < end and not self.reset_asked:
            csr = self.regs.get(("s", 0xE000_E010), 0)
            if csr & 3 == 3:        # SysTick enabled with TICKINT: the ms behind
                due = self.cycles() // (self.regs.get(("s", 0xE000_E014), 0) + 1)
                for _ in range(min(due - self.ticks_taken, 20)):
                    if not self.call_handler(15, "SysTick"):
                        break
                    self.ticks_taken += 1
            if self.inbox and self.rx is None and self.enabled(51):
                self.rx = self.inbox.pop(0)
                if not self.call_handler(16 + 51, "USART1"):
                    self.inbox.insert(0, self.rx)
                    self.rx = None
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
    ("print(machine.freq())\r", "48000000"),
    ("i = machine.lscpu(); print(i['CPU core'], i['Unique ID'])\r", "Arm Cortex-M33 1b1a19181716151413121110"),
    ("print(machine.reset_cause() == machine.PWRON_RESET)\r", "True"),
    ("t = time.ticks_ms(); time.sleep_ms(200); print(150 <= time.ticks_diff(time.ticks_ms(), t) < 400)\r", "True"),
    ("print(1.5 * 2, '%.2f' % (2 / 3))\r", "3.0 0.67"),
    ("machine.Pin(D6, machine.Pin.OUT)\r", "ValueError"),
    ("led = machine.Pin(LED, machine.Pin.OUT); led.value(0); print(led.value())\r", "0"),
    ("from can import CAN\r", ">>>"),
    ("c = CAN(2, CAN.SILENT_LOOPBACK, baudrate=500000)\r", ">>>"),
    ("c.send(b'\\x01\\x02\\x03', 0x123); print(c.any(), c.recv(0, timeout=100))\r",
     "True (291, False, False, 0, b'\\x01\\x02\\x03')"),
    ("c.send(b'hi', 0x1ABCDEF, extframe=True); print(c.recv(timeout=100))\r", "(28036591, True, False, 0, b'hi')"),
    ("c.send(b'', 0x7FF, rtr=True); print(c.recv(timeout=100))\r", "(2047, False, True, 0, b'')"),
    ("c.recv(timeout=50)\r", "OSError"),
    ("print(c.state() == CAN.ERROR_ACTIVE, c.info()[:2])\r", "True [0, 0]"),
    ("c.send(b'x', 0x800)\r", "ValueError"),
    ("c.send(bytes(12), 1, fdf=True)\r", "ValueError"),
    ("f = CAN(1, CAN.SILENT_LOOPBACK, baudrate=1000000, data_baudrate=4000000)\r", ">>>"),
    ("f.send(bytes(range(20)), 0x55, fdf=True, brs=True); print(f.recv(timeout=100))\r",
     "(85, False, False, 0, b'\\x00\\x01\\x02\\x03\\x04\\x05\\x06\\x07\\x08\\t\\n\\x0b\\x0c\\r\\x0e\\x0f\\x10\\x11\\x12\\x13')"),
    # 21 bytes: padded with 0 to the next CAN FD length, 24
    ("f.send(bytes(range(1, 22)), 0x56, fdf=True); print(len(f.recv(timeout=100)[4]))\r", "24"),
    ("n = CAN(2, CAN.NORMAL, baudrate=250000); n.send(b'\\xAA', 0x10, timeout=50)\r", "OSError"),
    ("CAN(2, CAN.NORMAL, baudrate=123457)\r", "ValueError"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin", nargs="?", default=os.path.join(HERE, "..", "target", "micropython-stm32c5.bin"))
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
        print(f"\n[emulate] interrupts taken: SysTick {chip.irqs['SysTick']}, USART1 {chip.irqs['USART1']}; "
              f"CAN frames sent: bus 1 {len(chip.cans[0].sent)}, bus 2 {len(chip.cans[1].sent)}; "
              f"{len(CHECKS) + 1 - failed}/{len(CHECKS) + 1} checks passed")
    for line in args.send:
        chip.type(line + "\r")
        print(chip.until(">>> "), end="")
    print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
