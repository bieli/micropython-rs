#!/usr/bin/env python3
"""Runs the CH585 firmware in an emulator (Unicorn's RV32IMC), with stubs
for the registers it touches, and talks to its REPL: a smoke test for a port
that has no board yet.

    python3 tools/emulate.py                      # target/micropython-ch585.bin
    python3 tools/emulate.py --send "print(6 * 7)" --send "import machine" ...
    python3 tools/emulate.py --check              # the built-in checks (CI)

What runs as on the chip: the reset code (startup.rs: .ramtext copied and
called from RAM, .data, .bss), the Rust code, the interpreter, the console's
output (UART1's THR, with LSR and TFC as an idle UART shows them) and its
input: each byte is delivered as UART1's interrupt, through the vector
table's entry 27 and the trap stub (the emulator does what the core would:
mepc, mcause, mstatus, then the handler; the stub's `mret` returns). SysTick
counts at 62.4 MHz of wall-clock time, starting near its wrap, so the wrap
interrupt (entry 12) and the 64-bit time run too.

What doesn't: the clock and the flash timing (the registers just store
values), the GPIO pins, the safe-access timing, and WCH's three custom CSRs
(0xBC0, 0x804, 0xBC1), which QEMU's RISC-V core doesn't know: those three
instructions are replaced by NOPs in the emulated image (reported). Needs
`pip install unicorn` (2.x).
"""

import argparse
import os
import struct
import sys
import time

try:
    from unicorn import Uc, UcError, UC_ARCH_RISCV, UC_MODE_RISCV32, UC_PROT_ALL
    from unicorn.riscv_const import (
        UC_RISCV_REG_PC, UC_RISCV_REG_MEPC, UC_RISCV_REG_MCAUSE, UC_RISCV_REG_MSTATUS,
    )
except ImportError:
    sys.exit("tools/emulate.py needs Unicorn 2: pip install unicorn")

HERE = os.path.dirname(os.path.abspath(__file__))
FLASH, FLASH_SIZE = 0x0000_0000, 512 * 1024
RAM, RAM_SIZE = 0x2000_0000, 128 * 1024
PERIPH, PERIPH_SIZE = 0x4000_0000, 0x1_0000
CORE, CORE_SIZE = 0xE000_E000, 0x2000
HZ = 62_400_000

UART1 = 0x4000_3400
# csrw 0xBC0/0x804/0xBC1, t0: WCH's CSRs (prefetch, INTSYSCR, ...)
WCH_CSRS = {0xBC029073: "csrw 0xbc0", 0x80429073: "csrw 0x804 (INTSYSCR)", 0xBC129073: "csrw 0xbc1"}


class Chip:
    def __init__(self, image):
        self.uc = Uc(UC_ARCH_RISCV, UC_MODE_RISCV32)
        self.uc.mem_map(FLASH, FLASH_SIZE, UC_PROT_ALL)
        self.uc.mem_map(RAM, RAM_SIZE, UC_PROT_ALL)
        self.patched = []
        image = bytearray(image)
        for off in range(0, len(image) - 3, 2):
            word, = struct.unpack_from("<I", image, off)
            if word in WCH_CSRS:
                image[off:off + 4] = struct.pack("<I", 0x00000013)  # nop
                self.patched.append((off, WCH_CSRS[word]))
        self.uc.mem_write(FLASH, bytes(image))
        self.regs = {}            # plain registers: what was written
        self.out = bytearray()    # UART1 TX
        self.inbox = bytearray()  # bytes the RX interrupt will deliver
        self.rx = None            # the byte in RBR now
        self.t0 = time.perf_counter()
        # SysTick starts 0.3 s before its wrap: the wrap interrupt runs early
        self.stk_base = (1 << 32) - int(0.3 * HZ)
        self.stk_sr = 0
        self.wraps_seen = 0
        self.irqs = {12: 0, 27: 0}
        self.uc.mmio_map(PERIPH, PERIPH_SIZE, self.p_read, None, self.p_write, None)
        self.uc.mmio_map(CORE, CORE_SIZE, self.c_read, None, self.c_write, None)
        self.uc.reg_write(UC_RISCV_REG_PC, FLASH)

    # ---- the chip's registers ----

    def p_read(self, uc, off, size, _):
        a = PERIPH + off
        if a == UART1 + 0x05:      # LSR: TX FIFO and line empty, data ready
            return 0x60 | (1 if self.rx is not None else 0)
        if a == UART1 + 0x04:      # IIR: data, or none pending
            return 0x04 if self.rx is not None else 0x01
        if a == UART1 + 0x08:      # RBR
            b, self.rx = self.rx, None
            return b if b is not None else 0
        if a == UART1 + 0x0B:      # TFC: the TX FIFO is empty
            return 0
        if a == 0x4000_1041:       # R8_CHIP_ID: CH585
            return 0x93
        if a == 0x4000_1044:       # R8_RESET_STATUS: power on
            return self.regs.get(a, 0x01) if size == 1 else 0x01
        return self.regs.get(a, 0) & ((1 << (8 * size)) - 1)

    def p_write(self, uc, off, size, value, _):
        a = PERIPH + off
        if a == UART1 + 0x08:
            self.out.append(value & 0xFF)
            return
        if a == 0x4000_1046 and value & 1:  # R8_RST_WDOG_CTRL: software reset
            raise SystemExit("the firmware asked for a software reset")
        self.regs[a] = value

    def cycles(self):
        return int((time.perf_counter() - self.t0) * HZ)

    def c_read(self, uc, off, size, _):
        a = CORE + off
        if a == 0xE000_F008:       # STK_CNTL
            return (self.stk_base + self.cycles()) & 0xFFFF_FFFF
        if a == 0xE000_F004:       # STK_SR
            return self.stk_sr
        return self.regs.get(a, 0)

    def c_write(self, uc, off, size, value, _):
        a = CORE + off
        if a == 0xE000_F004:
            self.stk_sr = value & 1
        elif a == 0xE000_F008:
            self.stk_base = (value - self.cycles()) & 0xFFFF_FFFF
        else:
            self.regs[a] = self.regs.get(a, 0) | value if a in (0xE000_E100,) else value

    # ---- running, and interrupts as the core takes them ----

    def irq_enabled(self, n):
        return self.regs.get(0xE000_E100, 0) >> n & 1

    def take_irq(self, n):
        """What the core does for interrupt n: mepc, mcause, mstatus (MPIE,
        MPP = machine), then the vector table's address for n (mtvec = 4|3)."""
        uc = self.uc
        st = uc.reg_read(UC_RISCV_REG_MSTATUS)
        if not st & 0x8 or not self.irq_enabled(n):
            return False
        handler, = struct.unpack("<I", uc.mem_read(4 + 4 * n, 4))
        if handler == 0:
            raise SystemExit(f"interrupt {n} has no handler in the vector table")
        uc.reg_write(UC_RISCV_REG_MEPC, uc.reg_read(UC_RISCV_REG_PC))
        uc.reg_write(UC_RISCV_REG_MCAUSE, 0x8000_0000 | n)
        uc.reg_write(UC_RISCV_REG_MSTATUS, (st & ~0x8) | 0x80 | 0x1800)
        uc.reg_write(UC_RISCV_REG_PC, handler)
        self.irqs[n] += 1
        return True

    def run(self, seconds):
        """Runs for `seconds` of wall time, taking interrupts between slices."""
        end = time.perf_counter() + seconds
        while time.perf_counter() < end:
            # SysTick's wrap: its flag, then its interrupt
            wraps = (self.stk_base + self.cycles()) >> 32
            if wraps > self.wraps_seen:
                self.wraps_seen = wraps
                self.stk_sr = 1
            if self.stk_sr and self.take_irq(12):
                pass
            elif self.inbox and self.rx is None and self.take_irq(27):
                self.rx = self.inbox.pop(0)
            pc = self.uc.reg_read(UC_RISCV_REG_PC)
            try:
                self.uc.emu_start(pc, 0xFFFF_FFFF, count=20_000)
            except UcError as e:
                pc = self.uc.reg_read(UC_RISCV_REG_PC)
                raise SystemExit(f"emulation stopped at pc {pc:#010x}: {e}")

    def type(self, text):
        self.inbox += text.encode()

    def until(self, marker, timeout=20.0):
        """Runs until `marker` appears in the output (new since the last call)."""
        start = len(self.out)
        end = time.perf_counter() + timeout
        while marker.encode() not in self.out[start:] and time.perf_counter() < end:
            self.run(0.05)
        return self.out[start:].decode("utf-8", "replace")


CHECKS = [
    # (what to type, what the output must contain)
    ("print(6 * 7)\r", "42"),
    ("x = [i * i for i in range(5)]; print(x, sum(x))\r", "[0, 1, 4, 9, 16] 30"),
    ("import machine, time\r", ">>>"),
    ("print(machine.freq())\r", "62400000"),
    ("i = machine.lscpu(); print(i['Model name'], i['CPU core'])\r", "CH585 (chip ID 0x93) QingKe V3C"),
    ("print(machine.reset_cause() == machine.PWRON_RESET)\r", "True"),
    ("t = time.ticks_ms(); time.sleep_ms(200); print(150 <= time.ticks_diff(time.ticks_ms(), t) < 400)\r", "True"),
    ("print(machine.Pin(PB4, machine.Pin.OUT).value())\r", ">>>"),
    ("machine.Pin(9, machine.Pin.OUT)\r", "ValueError"),  # PA9: the console's TX
    ("print(2 ** 40, 7 / 2, '%.3f' % 3.14159)\r", "1099511627776 3.5 3.142"),
    ("machine.unique_id()\r", "NotImplementedError"),
    ("def f(n): return 1 if n < 2 else n * f(n - 1)\r\r", ">>>"),
    ("print(f(5))\r", "120"),
]


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("bin", nargs="?", default=os.path.join(HERE, "..", "target", "micropython-ch585.bin"))
    p.add_argument("--send", action="append", default=[], help="a line to type at the REPL (repeatable)")
    p.add_argument("--check", action="store_true", help="run the built-in checks; exit 1 on a failure")
    args = p.parse_args()

    chip = Chip(open(args.bin, "rb").read())
    for off, what in chip.patched:
        print(f"[emulate] {off:#07x}: {what} -> nop (QEMU doesn't have WCH's CSRs)")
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
        # Ctrl-C stops an endless loop (the RX interrupt sets ABORT)
        chip.type("while True: pass\r\r")
        chip.run(1.0)
        chip.type("\x03")
        out = chip.until(">>> ", timeout=10)
        print(out, end="")
        if "KeyboardInterrupt" not in out:
            failed += 1
            print("\n[emulate] FAIL: Ctrl-C didn't stop `while True: pass`")
        print(f"\n[emulate] interrupts taken: SysTick {chip.irqs[12]}, UART1 {chip.irqs[27]}; "
              f"{len(CHECKS) + 1 - failed}/{len(CHECKS) + 1} checks passed")
        if chip.irqs[12] == 0:
            failed += 1
            print("[emulate] FAIL: the SysTick wrap interrupt never ran")
    for line in args.send:
        chip.type(line + "\r")
        print(chip.until(">>> "), end="")
    print()
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
