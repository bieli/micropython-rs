# machine on a PC: the TTGO T-Display's analog inputs, simulated (see
# micropython-pc/src/analog.rs), with the boards' ADC class, so their
# scripts read them unchanged:
#
#   from machine import ADC, Pin
#   adc = ADC(Pin(36))
#   print(adc.read(), adc.read_u16(), adc.read_uv())
#
# The window sets each input's signal. The pins are the TTGO's: 36 and 39,
# and 34 (half the battery's voltage). Pin only names a pin here: a PC has
# no GPIO to switch.


class Pin:
    IN = 1
    OUT = 3
    OPEN_DRAIN = 7
    PULL_UP = 2
    PULL_DOWN = 1

    def __init__(self, id, mode=-1, pull=-1, value=None):
        self._id = id


def _pin(pin):
    # A Pin object or a pin number
    if isinstance(pin, Pin):
        return pin._id
    return pin


class ADC:
    ATTN_0DB = 0
    ATTN_2_5DB = 1
    ATTN_6DB = 2
    ATTN_11DB = 3
    WIDTH_9BIT = 0
    WIDTH_10BIT = 1
    WIDTH_11BIT = 2
    WIDTH_12BIT = 3

    def __init__(self, pin, atten=3):
        self._id = _pin(pin)
        adc_read(self._id)          # ValueError for a pin without an ADC
        self.atten(atten)

    def read_u16(self):
        return (adc_read(self._id) * 65535 + 2047) // 4095

    def read(self):
        return adc_read(self._id)

    def read_uv(self):
        return adc_mv(self._id) * 1000

    def atten(self, atten):
        if atten != ADC.ATTN_11DB:
            raise ValueError('only ADC.ATTN_11DB (0-3.3 V)')

    def width(self, width):
        if width != ADC.WIDTH_12BIT:
            raise ValueError('only ADC.WIDTH_12BIT')
