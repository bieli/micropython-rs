/* The RP2040 on the W5500-EVB-Pico: 2 MB of QSPI flash, executed in place
 * (XIP) at 0x10000000 through a 16 KB cache, and 264 KB of SRAM: 256 KB
 * striped over four banks at 0x20000000, two 4 KB banks above it.
 *
 * The flash starts with the 256-byte second-stage bootloader (boot2), which
 * the ROM loads and checks first: it sets the flash up for XIP. */
MEMORY {
    BOOT2 : ORIGIN = 0x10000000, LENGTH = 0x100
    FLASH : ORIGIN = 0x10000100, LENGTH = 2048K - 0x100
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}

EXTERN(BOOT2_FIRMWARE)

SECTIONS {
    .boot2 ORIGIN(BOOT2) :
    {
        KEEP(*(.boot2));
    } > BOOT2
} INSERT BEFORE .text;
