# ssd1306: MicroPython's driver for SSD1306 OLED displays (128x64, 128x32,
# 72x40, 64x48, ...) on I2C or SPI. It draws with framebuf (built in, in
# Rust): fill, pixel, hline, vline, line, rect, fill_rect, text, scroll,
# blit go straight to its FrameBuffer (`oled.framebuf`); show() sends it.
#
#   from machine import I2C
#   import ssd1306
#   oled = ssd1306.SSD1306_I2C(128, 64, I2C(0))    # address 0x3C
#   oled.text('Hello', 0, 0)
#   oled.rect(0, 16, 128, 48, 1)
#   oled.show()
#
# SPI: SSD1306_SPI(128, 64, spi, dc, res, cs) with three output Pins.
# Importing it takes 13 of the board's function slots (the ESP32 has 96).

import framebuf


def _setup(self, width, height, external_vcc):
    self.width = width
    self.height = height
    self.external_vcc = external_vcc
    self.pages = height // 8
    self.buffer = bytearray(self.pages * width)
    fb = framebuf.FrameBuffer(self.buffer, width, height, framebuf.MONO_VLSB)
    self.framebuf = fb
    # framebuf's methods as the driver's: called without Python in between
    self.fill = fb.fill
    self.pixel = fb.pixel
    self.hline = fb.hline
    self.vline = fb.vline
    self.line = fb.line
    self.rect = fb.rect
    self.fill_rect = fb.fill_rect
    self.text = fb.text
    self.scroll = fb.scroll
    self.blit = fb.blit


# (Few calls deep: a board's stack holds 7 nested Python calls, fewer
# with Wi-Fi; creating the display is 4 with machine's I2C.)

class SSD1306:
    def __init__(self, width, height, external_vcc):
        _setup(self, width, height, external_vcc)
        self.init_display()

    def init_display(self):
        self.write_cmd(bytes((
            0xAE,                               # display off
            0x20, 0x00,                         # horizontal addressing
            0x40,                               # start line 0
            0xA1,                               # column 127 at SEG0
            0xA8, self.height - 1,              # multiplex ratio
            0xC8,                               # COM scan from the bottom
            0xD3, 0x00,                         # no offset
            0xDA, 0x02 if self.width > 2 * self.height else 0x12,
            0xD5, 0x80,                         # clock
            0xD9, 0x22 if self.external_vcc else 0xF1,   # precharge
            0xDB, 0x30,                         # VCOM deselect level
            0x81, 0xFF,                         # contrast
            0xA4,                               # show the RAM
            0xA6,                               # not inverted
            0x8D, 0x10 if self.external_vcc else 0x14,   # charge pump
            0x2E,                               # no scrolling
            0xAF,                               # display on
        )))
        self.fill(0)
        self.write_cmd(self._window())
        self.write_data(self.buffer)

    def poweroff(self):
        self.write_cmd(0xAE)

    def poweron(self):
        self.write_cmd(0xAF)

    def contrast(self, contrast):
        self.write_cmd(bytes((0x81, contrast)))

    def invert(self, invert):
        self.write_cmd(0xA7 if invert else 0xA6)

    def rotate(self, rotate):
        # 180 degrees (True) or not
        self.write_cmd(b'\xc0\xa0' if rotate else b'\xc8\xa1')

    def _window(self):
        # The columns and pages show() fills (a display narrower than 128
        # columns sits in their middle)
        x0 = (128 - self.width) // 2 if self.width < 128 else 0
        return bytes((0x21, x0, x0 + self.width - 1, 0x22, 0, self.pages - 1))

    def show(self):
        self.write_cmd(self._window())
        self.write_data(self.buffer)

    # The bus: commands (an int, or bytes of several) and the picture

    def write_cmd(self, cmd):
        data = bytes((cmd,)) if isinstance(cmd, int) else cmd
        if self.spi:
            self.cs.value(1)
            self.dc.value(0)
            self.cs.value(0)
            self.spi.write(data)
            self.cs.value(1)
        else:
            self.i2c.writeto(self.addr, b'\x00' + data)

    def write_data(self, buf):
        if self.spi:
            self.cs.value(1)
            self.dc.value(1)
            self.cs.value(0)
            self.spi.write(buf)
            self.cs.value(1)
        else:
            self.i2c.writeto(self.addr, b'\x40' + buf)


class SSD1306_I2C(SSD1306):
    def __init__(self, width, height, i2c, addr=0x3C, external_vcc=False):
        self.i2c = i2c
        self.addr = addr
        self.spi = None
        _setup(self, width, height, external_vcc)
        self.init_display()


class SSD1306_SPI(SSD1306):
    def __init__(self, width, height, spi, dc, res, cs, external_vcc=False):
        self.spi = spi
        self.dc = dc
        self.cs = cs
        import time
        cs.value(1)
        res.value(1)
        time.sleep_ms(1)
        res.value(0)                            # a reset pulse
        time.sleep_ms(10)
        res.value(1)
        _setup(self, width, height, external_vcc)
        self.init_display()
