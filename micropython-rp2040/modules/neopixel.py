# neopixel: MicroPython's NeoPixel class for WS2812 (NeoPixel) LEDs, on the
# firmware's ws2812_write (PIO0's state machine 0 sends the bits).
#
#   import machine, neopixel
#   np = neopixel.NeoPixel(machine.Pin(16), 1)   # the RP2040-Zero's RGB LED
#   np[0] = (255, 0, 0)                          # (red, green, blue)
#   np.write()
#
# The LEDs take green, red, blue: write() sends them in that order (ORDER,
# as MicroPython's). 3 bytes per LED (bpp=3; RGBW strips: not yet).

class NeoPixel:
    ORDER = (1, 0, 2, 3)

    def __init__(self, pin, n, bpp=3, timing=1):
        if bpp != 3:
            raise ValueError('bpp=3 only (RGB)')
        self.pin = pin if isinstance(pin, int) else pin._id
        self.n = n
        self.bpp = bpp
        self.buf = [(0, 0, 0)] * n

    def __len__(self):
        return self.n

    def __setitem__(self, i, color):
        self.buf[i] = (color[0], color[1], color[2])

    def __getitem__(self, i):
        return self.buf[i]

    def fill(self, color):
        c = (color[0], color[1], color[2])
        for i in range(self.n):
            self.buf[i] = c

    def write(self):
        out = []
        for c in self.buf:
            out.append(c[1] & 0xFF)
            out.append(c[0] & 0xFF)
            out.append(c[2] & 0xFF)
        ws2812_write(self.pin, bytes(out))
