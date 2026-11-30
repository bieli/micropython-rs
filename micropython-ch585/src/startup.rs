//! Reset, the vector table, the clock switch and the trap entries, in
//! assembly: what WCH's EVT `Startup/startup_CH585.S` and `highcode_init()`
//! (StdPeriphDriver/CH58x_sys.c, Apache-2.0) do, step by step, so the chip
//! starts the way every example of its SDK does.
//!
//! - 0x0000_0000: a jump to `_reset`; 0x0000_0004: the vector table, one
//!   address per interrupt number (datasheet table 3-1: NMI 2, exceptions 3,
//!   SysTick 12, UART1 27), with WCH's word 0xF3F9BDA9 at entry 4.
//! - `_reset`: gp and sp, `.ramtext` copied to RAM, the clock switched to
//!   62.4 MHz from RAM (the flash's timing changes with it), `.data` copied,
//!   `.bss` cleared, the core's CSRs as WCH sets them, mtvec, then `main`
//!   in machine mode with interrupts off (WCH's `mret` with mstatus 0x88
//!   enters `main` in user mode; machine mode keeps the CSRs reachable, for
//!   the critical sections).
//! - Two interrupts (SysTick: the 64-bit time; UART1: the console and
//!   Ctrl-C) and the exceptions, each through a stub that saves the
//!   caller-saved registers and calls Rust. Hardware stacking (INTSYSCR = 3,
//!   as WCH sets it) saves them too; the stub's own copy makes it right
//!   either way.
//!
//! UNTESTED on a chip: written from the datasheet (V1.6) and the SDK.

core::arch::global_asm!(
    r#"
    .section .init, "ax"
    .global _start
    .option push
    .option norvc
_start:
    j _reset

    .section .init.vectors, "a"
    .balign 4
    .global _vector_base
_vector_base:
    .word 0                     /* 0: reset (the jump above) */
    .word 0                     /* 1 */
    .word ch585_trap_fault      /* 2: NMI */
    .word ch585_trap_fault      /* 3: exceptions (HardFault) */
    .word 0xF3F9BDA9            /* 4: WCH's word, as in its table */
    .word ch585_trap_fault      /* 5: ECALL from machine mode */
    .word 0
    .word 0
    .word ch585_trap_fault      /* 8: ECALL from user mode */
    .word ch585_trap_fault      /* 9: breakpoint */
    .word 0
    .word 0
    .word ch585_trap_systick    /* 12: SysTick */
    .word 0
    .word 0                     /* 14: software interrupt */
    .word 0
    .word 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0  /* 16-26: TMR0 ... UART0 */
    .word ch585_trap_uart1      /* 27: UART1 */
    .word 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0  /* 28-39: RTC ... LED */
    .option pop

    .section .text._reset, "ax"
    .global _reset
_reset:
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    la sp, _stack_top

    /* .ramtext: flash -> RAM */
    la a0, __siramtext
    la a1, __sramtext
    la a2, __eramtext
1:  bgeu a1, a2, 2f
    lw t0, 0(a0)
    sw t0, 0(a1)
    addi a0, a0, 4
    addi a1, a1, 4
    j 1b
2:
    call ch585_clock_init

    /* .data: flash -> RAM */
    la a0, __sidata
    la a1, __sdata
    la a2, __edata
1:  bgeu a1, a2, 2f
    lw t0, 0(a0)
    sw t0, 0(a1)
    addi a0, a0, 4
    addi a1, a1, 4
    j 1b
2:
    /* .bss = 0 */
    la a0, __sbss
    la a1, __ebss
1:  bgeu a0, a1, 2f
    sw zero, 0(a0)
    addi a0, a0, 4
    j 1b
2:
    /* As WCH's startup: prefetch on (0xBC0 = 0x25), nested interrupts and
       hardware stacking (INTSYSCR 0x804 = 3), 0xBC1 = 1 */
    li t0, 0x25
    csrw 0xbc0, t0
    li t0, 0x3
    csrw 0x804, t0
    li t0, 0x1
    csrw 0xbc1, t0
    /* mtvec: the table's address | 3 (vectored, entries are addresses) */
    la t0, _vector_base
    ori t0, t0, 3
    csrw mtvec, t0
    /* mstatus: machine mode stays, interrupts off (main enables them) */
    csrci mstatus, 8
    call main
3:  j 3b

/* highcode_init(): HSI 16 MHz -> PLL 624 MHz, /2 = 312 MHz, /5 = 62.4 MHz
   (CLK_SOURCE_HSI_PLL_62_4MHz = 0x145), the flash timing for it, the
   internal 32 kHz oscillator on. Runs from RAM, interrupts off. */
    .section .ramtext.clock_init, "ax"
    .global ch585_clock_init
ch585_clock_init:
    li t0, 0x40001010           /* R32_SAFE_MODE_CTRL */
    lw t1, 0(t0)
    ori t1, t1, 0x10            /* |= RB_XROM_312M_SEL */
    sw t1, 0(t0)
    lbu t1, 0(t0)
    andi t1, t1, 0xFE           /* R8_SAFE_MODE_CTRL &= ~RB_SAFE_AUTO_EN */
    sb t1, 0(t0)
    li t2, 0x40001040           /* R8_SAFE_ACCESS_SIG: 0x57, 0xA8 */
    fence.i
    li t1, 0x57
    sb t1, 0(t2)
    li t1, 0xA8
    sb t1, 0(t2)
    fence.i
    li t3, 0x40001048           /* R32_MISC_CTRL |= 5 | 3 << 25 */
    lw t1, 0(t3)
    li t4, 0x06000005
    or t1, t1, t4
    sw t1, 0(t3)
    li t3, 0x4000104B           /* R8_PLL_CONFIG &= ~(1 << 5) */
    lbu t1, 0(t3)
    andi t1, t1, 0xDF
    sb t1, 0(t3)
    li t3, 0x4000100A           /* R8_HFCK_PWR_CTRL |= RC16M_PON | PLL_PON */
    lbu t1, 0(t3)
    ori t1, t1, 0x12
    sb t1, 0(t3)
    li t3, 0x40001008           /* R16_CLK_SYS_CFG = 0x145 */
    li t1, 0x145
    sh t1, 0(t3)
    li t3, 0x40001805           /* R8_FLASH_SCK &= ~(1 << 4) */
    lbu t1, 0(t3)
    andi t1, t1, 0xEF
    sb t1, 0(t3)
    li t3, 0x40001807           /* R8_FLASH_CFG = 0x02 */
    li t1, 0x02
    sb t1, 0(t3)
    li t3, 0x4000104E           /* R8_XT32M_TUNE = (x & ~3) | 1 */
    lbu t1, 0(t3)
    andi t1, t1, 0xFC
    ori t1, t1, 0x01
    sb t1, 0(t3)
    li t3, 0x4000102F           /* R8_CK32K_CONFIG |= RB_CLK_INT32K_PON */
    lbu t1, 0(t3)
    ori t1, t1, 0x02
    sb t1, 0(t3)
    lbu t1, 0(t0)
    ori t1, t1, 0x01            /* R8_SAFE_MODE_CTRL |= RB_SAFE_AUTO_EN */
    sb t1, 0(t0)
    sb zero, 0(t2)              /* safe access off */
    fence.i
    ret

/* The interrupt stubs: the caller-saved registers, a Rust call, mret */
    .section .text.traps, "ax"
    .macro TRAP_STUB name, handler
    .balign 4
    .global \name
\name:
    addi sp, sp, -64
    sw ra, 0(sp)
    sw t0, 4(sp)
    sw t1, 8(sp)
    sw t2, 12(sp)
    sw a0, 16(sp)
    sw a1, 20(sp)
    sw a2, 24(sp)
    sw a3, 28(sp)
    sw a4, 32(sp)
    sw a5, 36(sp)
    sw a6, 40(sp)
    sw a7, 44(sp)
    sw t3, 48(sp)
    sw t4, 52(sp)
    sw t5, 56(sp)
    sw t6, 60(sp)
    call \handler
    lw ra, 0(sp)
    lw t0, 4(sp)
    lw t1, 8(sp)
    lw t2, 12(sp)
    lw a0, 16(sp)
    lw a1, 20(sp)
    lw a2, 24(sp)
    lw a3, 28(sp)
    lw a4, 32(sp)
    lw a5, 36(sp)
    lw a6, 40(sp)
    lw a7, 44(sp)
    lw t3, 48(sp)
    lw t4, 52(sp)
    lw t5, 56(sp)
    lw t6, 60(sp)
    addi sp, sp, 64
    mret
    .endm

    TRAP_STUB ch585_trap_systick, ch585_systick_irq
    TRAP_STUB ch585_trap_uart1, ch585_uart1_irq

/* Exceptions and NMI: mcause, mepc, mtval and the old sp to Rust, on a
   fresh stack (the old one may be what overflowed); never returns */
    .balign 4
    .global ch585_trap_fault
ch585_trap_fault:
    csrr a0, mcause
    csrr a1, mepc
    csrr a2, mtval
    mv a3, sp
    la sp, _stack_top
    call ch585_fault
4:  j 4b
"#
);
