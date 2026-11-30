/* The nRF54LM20A's application core (Zephyr's nrf54lm20_a_b.dtsi):
 * 2036 KB of RRAM at 0, 511 KB of SRAM at 0x20000000, whose first 0x60
 * bytes Zephyr keeps for itself (this firmware starts at 0x100 to stay
 * clear of them). No bootloader: the image starts at 0 (secure). */
MEMORY
{
    FLASH : ORIGIN = 0x00000000, LENGTH = 2036K
    RAM   : ORIGIN = 0x20000100, LENGTH = 511K - 0x100
}
