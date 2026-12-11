/* The STM32F411CEU6 (RM0383): 512 KB of flash at 0x08000000 in sectors of
 * 16, 16, 16, 16, 64, 128, 128 and 128 KB; 128 KB of SRAM at 0x20000000.
 * The firmware may take all of it: the full build outgrew sectors 0-6 (384
 * KB). Files, when they come, need a sector of their own back. */
MEMORY
{
    FLASH : ORIGIN = 0x08000000, LENGTH = 512K
    RAM   : ORIGIN = 0x20000000, LENGTH = 128K
}
