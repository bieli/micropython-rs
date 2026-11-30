#!/usr/bin/env python3
"""Runs the Black Pill (STM32F411) firmware's UART-console build in an
emulator (Unicorn's Cortex-M4), with models of the registers it touches, and
talks to its REPL: a check that runs without the board (and in CI).

    make emulate                                  # builds CONSOLE=uart, then runs this
    python3 tools/emulate.py --check target/micropython-stm32f411.bin

What runs as on the chip: cortex-m-rt's reset code (the FPU, .data, .bss)
from the image at 0x08000000, stm32f4xx-hal's clock bring-up (HSERDY and
PLLRDY reported), the Rust code, the interpreter, the MPU stack guard, the
console (USART1: SR's RXNE/TXE, DR) and SysTick. Interrupts: Unicorn has no
NVIC, so between slices the emulator saves the CPU's registers and calls
the handler from the firmware's vector table (VTOR + 4 * (16 + n)): SysTick
every millisecond of wall-clock time, USART1 (37) per received byte, when
enabled and PRIMASK is clear.

Not modelled: USB (the default build's console), the PLL's timing, the
pins' electrical side. Needs `pip install unicorn` (2.x).
"""

import argparse
import os
import struct
import sys
import time

try:
    from unicorn import Uc, UcError, UC_ARCH_ARM, UC_MODE_THUMB, UC_MODE_MCLASS, UC_PROT_ALL
    from unicorn.arm_const import (
        UC_CPU_ARM_CORTEX_M4, UC_ARM_REG_PC, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PRIMASK,
        UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
        UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
        UC_ARM_REG_R12, UC_ARM_REG_XPSR, UC_ARM_REG_CONTROL,
    )
except ImportError:
    sys.exit("tools/emulate.py needs Unicorn 2: pip install unicorn")

HERE = os.path.dirname(os.path.abspath(__file__))
APP = 0x0800_0000
SYSMEM = 0x1FFF_0000        # the ROM bootloader; UID at 0x1FFF7A10, flash size at 0x1FFF7A22
RAM, RAM_SIZE = 0x2000_0000, 128 * 1024
HZ = 96_000_000
USART1 = 0x4001_1000
USART1_IRQ = 37
RETURN_MAGIC = 0x0807_FF00  # the files' sector (empty here): a `b .`
SAVED = [UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3, UC_ARM_REG_R4, UC_ARM_REG_R5,
         UC_ARM_REG_R6, UC_ARM_REG_R7, UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
         UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PC, UC_ARM_REG_XPSR]


class Chip:
    def __init__(self, image):
        uc = self.uc = Uc(UC_ARCH_ARM, UC_MODE_THUMB | UC_MODE_MCLASS)
        uc.ctl_set_cpu_model(UC_CPU_ARM_CORTEX_M4)
        uc.mem_map(0x0800_0000, 512 * 1024, UC_PROT_ALL)
        uc.mem_map(SYSMEM, 0x1_0000, UC_PROT_ALL)
        uc.mem_map(RAM, RAM_SIZE, UC_PROT_ALL)
        uc.mem_write(APP, image)
        uc.mem_write(SYSMEM + 0x7A10, bytes(range(0x10, 0x1C)))
        uc.mem_write(SYSMEM + 0x7A22, struct.pack("<H", 512))
        uc.mem_write(RETURN_MAGIC, b"\xfe\xe7")
        self.regs = {}
        self.out = bytearray()
        self.inbox = bytearray()
        self.rx = None
        self.t0 = time.perf_counter()
        self.ticks_taken = 0
        self.irqs = {"SysTick": 0, "USART1": 0}
        self.reset_asked = False
        uc.mmio_map(0x4000_0000, 0x0010_0000, self.apb_read, None, self.apb_write, None)
        uc.mmio_map(0xE000_0000, 0x0010_0000, self.ppb_read, None, self.ppb_write, None)
        sp, pc = struct.unpack("<2I", image[:8])
        uc.reg_write(UC_ARM_REG_SP, sp)
        uc.reg_write(UC_ARM_REG_PC, pc)

    # ---- the registers ----

    def apb_read(self, uc, off, size, _):
        a = 0x4000_0000 + off
        if a == 0x4002_3800:        # RCC_CR: HSI, HSE, PLL, PLLI2S ready
            return self.regs.get(a, 0) | 1 << 1 | 1 << 17 | 1 << 25 | 1 << 27
        if a == 0x4002_3874:        # RCC_CSR: POR + PIN, a power on
            return 1 << 27 | 1 << 26
        if a == USART1:             # SR: TXE, TC, RXNE when a byte waits
            return 0xC0 | (0x20 if self.rx is not None else 0)
        if a == USART1 + 0x04:      # DR
            b, self.rx = self.rx, None
            return b if b is not None else 0
        if 0x4002_0000 <= a < 0x4002_2000 and a & 0x3FF == 0x10:   # GPIOx_IDR: what ODR drives
            return self.regs.get(a + 4, 0)
        return self.regs.get(a, 0)

    def apb_write(self, uc, off, size, value, _):
        a = 0x4000_0000 + off
        if a == USART1 + 0x04:
            self.out.append(value & 0xFF)
            return
        if 0x4002_0000 <= a < 0x4002_2000 and a & 0x3FF == 0x18:   # GPIOx_BSRR -> ODR
            odr = a - 4
            v = self.regs.get(odr, 0)
            v = (v | (value & 0xFFFF)) & ~(value >> 16)
            self.regs[odr] = v
            return
        self.regs[a] = value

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
            if self.inbox and self.rx is None and self.enabled(USART1_IRQ):
                self.rx = self.inbox.pop(0)
                if not self.call_handler(16 + USART1_IRQ, "USART1"):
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
    ("print(machine.freq())\r", "96000000"),
    ("i = machine.lscpu(); print(i['CPU core'], i['Unique ID'], i['Flash size'])\r",
     "Arm Cortex-M4F 1b1a19181716151413121110 524288"),
    ("print(machine.reset_cause() == machine.PWRON_RESET)\r", "True"),
    ("t = time.ticks_ms(); time.sleep_ms(200); print(150 <= time.ticks_diff(time.ticks_ms(), t) < 400)\r", "True"),
    ("print(1.5 * 2, '%.2f' % (2 / 3))\r", "3.0 0.67"),
    ("machine.Pin(PA9, machine.Pin.OUT)\r", "ValueError"),
    ("p = machine.Pin(PB5, machine.Pin.OUT); p.value(1); print(p.value()); p.value(0); print(p.value())\r", "1\r\n0"),
    ("led = machine.Pin(LED, machine.Pin.OUT); led.value(0); print(led.value())\r", "0"),
    ("print(len(machine.unique_id()))\r", "12"),
    ("def f(n): return 1 if n < 2 else n * f(n - 1)\r\r", ">>>"),
    ("print(f(4))\r", "24"),
    # How deep a script may call here (the stack's measure)
    ("def d(n):\r    return n if n == 0 else d(n - 1)\r\r", ">>>"),
    ("m = 0\rfor k in range(1, 12):\r    try:\r        d(k); m = k\r    except RecursionError:\r        break\r\r", ">>>"),
    ("print('max depth', m)\r", "max depth"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin", nargs="?", default=os.path.join(HERE, "..", "target", "micropython-stm32f411.bin"))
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
              f"{len(CHECKS) + 1 - failed}/{len(CHECKS) + 1} checks passed")
    for line in args.send:
        chip.type(line + "\r")
        print(chip.until(">>> "), end="")
    print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
