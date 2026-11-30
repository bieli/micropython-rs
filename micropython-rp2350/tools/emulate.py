#!/usr/bin/env python3
"""Runs the XIAO RP2350 firmware's UART-console build in an emulator
(Unicorn's Cortex-M33), with models of the registers it touches, and talks
to its REPL: a smoke test for a port that has no board yet.

    make emulate                                  # builds CONSOLE=uart, then runs this
    python3 tools/emulate.py --check target/micropython-rp2350.bin

What runs as on the chip: cortex-m-rt's reset code from the image at
0x10000000 (the boot ROM, which would check the IMAGE_DEF block first, is
skipped), rp235x-hal's clock bring-up (the crystal, both PLLs, the glitchless
clock switches: CLK_REF/SYS_SELECTED follow CTRL's source, as the HAL waits
for exactly that), RESETS, the TICKS, TIMER0's microsecond counter (wall
clock), the SIO's spinlocks (critical sections) and GPIO registers, the
pads and IO_BANK0, UART0 (a PL011: DR, FR) and its receive interrupt
(UART0_IRQ, 33) through the firmware's vector table: Unicorn has no NVIC,
so between slices the emulator saves the CPU's registers and calls the
handler, honouring PRIMASK and NVIC_ISER. The RP2350's atomic register
aliases (+0x1000 XOR, +0x2000 SET, +0x3000 CLR) are applied.

Not modelled: the USB controller (the default build's console), the boot
ROM, the PLLs' real timing. Needs `pip install unicorn` (2.x).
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
FLASH = 0x1000_0000
RAM, RAM_SIZE = 0x2000_0000, 0x8_2000   # SRAM0-9
UART0 = 0x4007_0000
UART0_IRQ = 33
RETURN_MAGIC = 0x0000_7F00              # in the (unused) boot ROM: a `b .`
SAVED = [UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
         UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
         UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_XPSR]


class Chip:
    def __init__(self, image):
        uc = self.uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        uc.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M33)
        uc.mem_map(0, 0x8000, UC_PROT_ALL)
        uc.mem_map(FLASH, 2 * 1024 * 1024, UC_PROT_ALL)
        uc.mem_map(RAM, RAM_SIZE, UC_PROT_ALL)
        uc.mem_write(FLASH, image)
        uc.mem_write(RETURN_MAGIC, b"\xfe\xe7")
        self.regs = {}
        self.out = bytearray()
        self.inbox = bytearray()
        self.rx = None
        self.t0 = time.perf_counter()
        self.irqs = {"UART0": 0}
        self.reset_asked = False
        uc.mmio_map(0x4000_0000, 0x0020_0000, self.apb_read, None, self.apb_write, None)
        uc.mmio_map(0xD000_0000, 0x0001_0000, self.sio_read, None, self.sio_write, None)
        uc.mmio_map(0xE000_0000, 0x0010_0000, self.ppb_read, None, self.ppb_write, None)
        sp, pc = struct.unpack("<2I", image[:8])
        uc.reg_write(UC_ARM_REG_SP, sp)
        uc.reg_write(UC_ARM_REG_PC, pc)

    def us(self):
        return int((time.perf_counter() - self.t0) * 1_000_000)

    # ---- APB peripherals, with the atomic aliases ----

    def reg(self, a):
        return self.regs.get(a, 0)

    def apb_read(self, uc, off, size, _):
        a = 0x4000_0000 + (off & ~0x3000)
        if a == 0x4000_0000:                    # SYSINFO.CHIP_ID (an RP2350's shape)
            return 0x2000_4927
        if a == 0x4001_0038:                    # CLK_REF_SELECTED: one-hot of CTRL.SRC
            return 1 << (self.reg(0x4001_0030) & 3)
        if a == 0x4001_0044:                    # CLK_SYS_SELECTED: one-hot of CTRL.SRC
            return 1 << (self.reg(0x4001_003C) & 1)
        if a == 0x4002_0008:                    # RESETS.RESET_DONE: what isn't held
            return ~self.reg(0x4002_0000) & 0xFFFF_FFFF
        if a == 0x4004_8004:                    # XOSC.STATUS: enabled, stable
            return 1 << 31 | 1 << 12
        if a in (0x4005_0000, 0x4005_8000):     # PLL_SYS/USB.CS: locked
            return self.reg(a) | 1 << 31
        if a == UART0:                          # UARTDR: the byte received
            b, self.rx = self.rx, None
            return b if b is not None else 0
        if a == UART0 + 0x18:                   # UARTFR: RXFE when nothing waits
            return 0 if self.rx is not None else 1 << 4
        if a == 0x400B_0024:                    # TIMER0.TIMERAWH
            return self.us() >> 32
        if a == 0x400B_0028:                    # TIMER0.TIMERAWL
            return self.us() & 0xFFFF_FFFF
        if a == 0x4010_002C:                    # POWMAN.CHIP_RESET: power on
            return 1 << 16
        return self.reg(a)

    def apb_write(self, uc, off, size, value, _):
        a = 0x4000_0000 + (off & ~0x3000)
        kind = off >> 12 & 3
        if a == UART0 and kind == 0:
            self.out.append(value & 0xFF)
            return
        old = self.reg(a)
        self.regs[a] = [value, old ^ value, old | value, old & ~value][kind]

    # ---- SIO: spinlocks, GPIO ----

    def sio_read(self, uc, off, size, _):
        if 0x100 <= off < 0x180:                # SPINLOCKn: claimed
            return 1 << ((off - 0x100) // 4)
        if off == 0x004:                        # GPIO_IN: what's driven
            return self.regs.get(("sio", 0x010), 0)
        return self.regs.get(("sio", off), 0)

    def sio_write(self, uc, off, size, value, _):
        if 0x100 <= off < 0x180:
            return
        # GPIO_OUT 0x10 / OE 0x30: +8 SET, +0x10 CLR, +0x18 XOR
        for base in (0x010, 0x030):
            k = ("sio", base)
            if off == base + 0x08:
                self.regs[k] = self.regs.get(k, 0) | value
                return
            if off == base + 0x10:
                self.regs[k] = self.regs.get(k, 0) & ~value
                return
            if off == base + 0x18:
                self.regs[k] = self.regs.get(k, 0) ^ value
                return
        self.regs[("sio", off)] = value

    # ---- the core's PPB ----

    def ppb_read(self, uc, off, size, _):
        return self.regs.get(("ppb", off), 0)

    def ppb_write(self, uc, off, size, value, _):
        a = 0xE000_0000 + off
        if a == 0xE000_ED0C and value >> 16 == 0x05FA and value & 4:  # AIRCR SYSRESETREQ
            self.reset_asked = True
            uc.emu_stop()
            return
        if 0xE000_E100 <= a < 0xE000_E120:
            k = ("ppb", off)
            self.regs[k] = self.regs.get(k, 0) | value
            return
        if 0xE000_E180 <= a < 0xE000_E1A0:
            k = ("ppb", off - 0x80)
            self.regs[k] = self.regs.get(k, 0) & ~value
            return
        self.regs[("ppb", off)] = value

    # ---- interrupts, the emulator's way ----

    def enabled(self, irq):
        return self.regs.get(("ppb", 0xE100 + 4 * (irq // 32)), 0) >> (irq % 32) & 1

    def call_handler(self, entry, name):
        uc = self.uc
        if uc.reg_read(UC_ARM_REG_PRIMASK) & 1:
            return False
        vtor = self.regs.get(("ppb", 0xED08), FLASH)
        handler, = struct.unpack("<I", uc.mem_read(vtor + 4 * entry, 4))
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

    def run(self, seconds):
        end = time.perf_counter() + seconds
        while time.perf_counter() < end and not self.reset_asked:
            if self.inbox and self.rx is None and self.enabled(UART0_IRQ):
                self.rx = self.inbox.pop(0)
                if not self.call_handler(16 + UART0_IRQ, "UART0"):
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
    ("print(machine.freq())\r", "150000000"),
    ("i = machine.lscpu(); print(i['CPU core'][:14], i['Console'][:5])\r", "Arm Cortex-M33 UART0"),
    ("print(machine.reset_cause() == machine.PWRON_RESET)\r", "True"),
    ("t = time.ticks_ms(); time.sleep_ms(200); print(150 <= time.ticks_diff(time.ticks_ms(), t) < 400)\r", "True"),
    ("print(1.5 * 2, '%.2f' % (2 / 3))\r", "3.0 0.67"),
    ("machine.Pin(D6, machine.Pin.OUT)\r", "ValueError"),
    ("p = machine.Pin(D3, machine.Pin.OUT); p.value(1); print(p.value()); p.value(0); print(p.value())\r", "1\r\n0"),
    ("led = machine.Pin(LED, machine.Pin.OUT); led.value(0); print(led.value())\r", "0"),
    ("machine.unique_id()\r", "NotImplementedError"),
    ("def f(n): return 1 if n < 2 else n * f(n - 1)\r\r", ">>>"),
    ("print(f(6))\r", "720"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin", nargs="?", default=os.path.join(HERE, "..", "target", "micropython-rp2350.bin"))
    p.add_argument("--send", action="append", default=[], help="a line to type at the REPL (repeatable)")
    p.add_argument("--check", action="store_true", help="run the built-in checks; exit 1 on a failure")
    args = p.parse_args()

    chip = Chip(open(args.bin, "rb").read())
    banner = chip.until(">>> ", timeout=30)
    print(banner, end="")
    if ">>> " not in banner:
        print("\n[emulate] FAIL: no REPL prompt (is it the CONSOLE=uart build?)")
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
        print(f"\n[emulate] interrupts taken: UART0 {chip.irqs['UART0']}; "
              f"{len(CHECKS) + 1 - failed}/{len(CHECKS) + 1} checks passed")
    for line in args.send:
        chip.type(line + "\r")
        print(chip.until(">>> "), end="")
    print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
