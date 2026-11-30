/* The CH585's memory map (datasheet V1.6, 2.x "Memory map"; WCH's EVT
 * Ld/Link.ld): CodeFlash 448 KB at 0 (the DataFlash, 32 KB at 0x70000, and
 * the 24 KB BootLoader at 0x78000 follow it), SRAM 128 KB at 0x20000000
 * (RAM96K, then RAM32K). The CH584 has 96 KB of SRAM: LENGTH = 96K.
 *
 * No runtime crate: src/startup.rs has the reset code, the vector table
 * and the trap entries, and this script is the whole layout. */

ENTRY(_start)

MEMORY
{
    FLASH (rx)  : ORIGIN = 0x00000000, LENGTH = 448K
    RAM   (xrw) : ORIGIN = 0x20000000, LENGTH = 128K
}

SECTIONS
{
    /* The reset jump at 0, the vector table right after it (mtvec = 4 | 3:
     * vectored, a table of addresses, entry n for interrupt n) */
    .init 0x00000000 :
    {
        KEEP(*(.init))
        KEEP(*(.init.vectors))
    } > FLASH

    .text :
    {
        . = ALIGN(4);
        *(.text._reset)
        *(.text.traps)
        *(.text .text.*)
        . = ALIGN(4);
    } > FLASH

    .rodata :
    {
        . = ALIGN(4);
        *(.srodata .srodata.*)
        *(.rodata .rodata.*)
        . = ALIGN(4);
    } > FLASH

    /* Code that must run from RAM (the clock switch changes the flash's
     * timing), copied there by the reset code before it's called */
    .ramtext : ALIGN(4)
    {
        __sramtext = .;
        *(.ramtext .ramtext.*)
        . = ALIGN(4);
        __eramtext = .;
    } > RAM AT > FLASH
    __siramtext = LOADADDR(.ramtext);

    .data : ALIGN(4)
    {
        __sdata = .;
        *(.data .data.*)
        PROVIDE(__global_pointer$ = . + 0x800);
        *(.sdata .sdata.*)
        . = ALIGN(4);
        __edata = .;
    } > RAM AT > FLASH
    __sidata = LOADADDR(.data);

    .bss (NOLOAD) : ALIGN(4)
    {
        __sbss = .;
        *(.sbss .sbss.*)
        *(.bss .bss.*)
        *(COMMON)
        . = ALIGN(4);
        __ebss = .;
    } > RAM

    /* Not cleared at boot: the crash record */
    .uninit (NOLOAD) : ALIGN(4)
    {
        *(.uninit .uninit.*)
        . = ALIGN(16);
        __euninit = .;
    } > RAM

    /* The stack: the rest of the RAM, down from its top */
    _stack_top = ORIGIN(RAM) + LENGTH(RAM);

    /DISCARD/ :
    {
        *(.eh_frame .eh_frame_hdr)
    }
}

ASSERT(__euninit + 32K <= _stack_top, "less than 32 KB of RAM is left for the stack");
