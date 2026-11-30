/* The STM32C5A3CG on the Seeed XIAO STM32C5 (ST's stm32c5a3xx.h and the
 * Zephyr board xiao_stm32c5): 1 MB of flash at 0x08000000, 256 KB of SRAM
 * at 0x20000000 (SRAM1 128 KB, then SRAM2 128 KB).
 *
 * The board's TinyUF2 bootloader keeps the first 32 KB and starts the
 * application at 0x08008000; Zephyr's layout gives it 488 KB there
 * ("aligned with the UF2 layout", the OTA slot and storage after it). */
MEMORY
{
    FLASH : ORIGIN = 0x08008000, LENGTH = 488K
    RAM   : ORIGIN = 0x20000000, LENGTH = 256K
}
