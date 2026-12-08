# ssd1306: MicroPython's driver for SSD1306 OLED displays (128x64, 128x32,
# 72x40, 64x48, ...) on I2C or SPI, with framebuf's drawing methods built in
# (there is no framebuf module): fill, pixel, hline, vline, line, rect,
# fill_rect, text, scroll. They draw into a bytearray; show() sends it.
#
#   from machine import I2C
#   import ssd1306
#   oled = ssd1306.SSD1306_I2C(128, 64, I2C(0))    # address 0x3C
#   oled.text('Hello', 0, 0)
#   oled.rect(0, 16, 128, 48, 1)
#   oled.show()
#
# SPI: SSD1306_SPI(128, 64, spi, dc, res, cs) with three output Pins.
# Importing it takes 23 of the board's function slots (the ESP32 has 96).
# text() draws 8x8 cells as framebuf does (16 characters on 128 pixels),
# only the set pixels; its letters are X11's 5x8 "fixed" font (public
# domain, as embedded-graphics has it): ' ' to '~', '?' for the others.

# 5 columns a letter (bit 0 at the top), ' ' to '~'
_FONT = (
    b'\x00\x00\x00\x00\x00\x00\x00\x5e\x00\x00\x00\x0e\x00\x0e\x00\x14\x7f\x14\x7f\x14\x04\x2a\x7f\x2a\x10\x00\x16\x08\x34\x00\x36\x49\x36\x40\x00\x00\x00\x0e\x00\x00'
    b'\x00\x3c\x42\x00\x00\x00\x42\x3c\x00\x00\x54\x38\x38\x54\x00\x10\x10\x7c\x10\x10\x00\x80\x60\x20\x00\x10\x10\x10\x10\x00\x00\x40\xe0\x40\x00\x60\x10\x08\x06\x00'
    b'\x00\x3c\x42\x3c\x00\x00\x44\x7e\x40\x00\x64\x52\x52\x4c\x00\x22\x4a\x4e\x32\x00\x18\x14\x7e\x10\x00\x2e\x4a\x4a\x32\x00\x3c\x4a\x4a\x30\x00\x02\x62\x1a\x06\x00'
    b'\x34\x4a\x4a\x34\x00\x0c\x52\x52\x3c\x00\x00\x6c\x6c\x00\x00\x00\x80\x6c\x2c\x00\x00\x18\x24\x42\x00\x28\x28\x28\x28\x00\x00\x42\x24\x18\x00\x00\x04\x52\x0c\x00'
    b'\x3c\x42\x99\xa5\x1e\x7c\x12\x12\x7c\x00\x7e\x4a\x4a\x34\x00\x3c\x42\x42\x24\x00\x7e\x42\x42\x3c\x00\x7e\x4a\x4a\x42\x00\x7e\x0a\x0a\x02\x00\x3c\x42\x52\x34\x00'
    b'\x7e\x08\x08\x7e\x00\x00\x42\x7e\x42\x00\x20\x42\x3e\x02\x00\x7e\x08\x34\x42\x00\x7e\x40\x40\x40\x00\x7e\x0c\x0c\x7e\x00\x7e\x0c\x38\x7e\x00\x3c\x42\x42\x3c\x00'
    b'\x7e\x12\x12\x0c\x00\x3c\x52\x62\xbc\x00\x7e\x12\x12\x6c\x00\x24\x4a\x52\x24\x00\x00\x02\x7e\x02\x00\x3e\x40\x40\x3e\x00\x1e\x60\x60\x1e\x00\x7e\x30\x30\x7e\x00'
    b'\x66\x18\x18\x66\x00\x06\x08\x70\x08\x06\x62\x52\x4a\x46\x00\x00\x7e\x42\x42\x00\x06\x08\x10\x60\x00\x00\x42\x42\x7e\x00\x00\x04\x02\x04\x00\x80\x80\x80\x80\x00'
    b'\x00\x02\x04\x00\x00\x30\x48\x48\x78\x00\x7e\x48\x48\x30\x00\x00\x30\x48\x48\x00\x30\x48\x48\x7e\x00\x30\x68\x58\x10\x00\x10\x7c\x12\x04\x00\x10\xa8\xa8\x70\x00'
    b'\x7e\x08\x08\x70\x00\x00\x48\x7a\x40\x00\x00\x40\x80\x7a\x00\x7e\x10\x10\x68\x00\x00\x42\x7e\x40\x00\x78\x08\x70\x08\x70\x78\x08\x08\x70\x00\x30\x48\x48\x30\x00'
    b'\xf8\x28\x28\x10\x00\x10\x28\x28\xf8\x00\x78\x10\x08\x10\x00\x00\x50\x58\x28\x00\x08\x3e\x48\x20\x00\x38\x40\x40\x78\x00\x00\x38\x40\x38\x00\x38\x40\x30\x40\x38'
    b'\x48\x30\x30\x48\x00\x58\xa0\xa0\x78\x00\x48\x68\x58\x48\x00\x08\x2a\x55\x41\x00\x00\x00\x7e\x00\x00\x41\x55\x2a\x08\x00\x04\x02\x04\x02\x00'
)


def _setup(self, width, height, external_vcc):
    self.width = width
    self.height = height
    self.external_vcc = external_vcc
    self.pages = height // 8
    self.buffer = bytearray(self.pages * width)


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

    # Drawing (framebuf's methods; c is 1 or 0)

    def fill(self, c):
        self.buffer[:] = (b'\xff' if c else b'\x00') * len(self.buffer)

    def pixel(self, x, y, c=None):
        if not (0 <= x < self.width and 0 <= y < self.height):
            return None if c is not None else 0
        i = x + (y >> 3) * self.width
        bit = 1 << (y & 7)
        if c is None:
            return 1 if self.buffer[i] & bit else 0
        if c:
            self.buffer[i] |= bit
        else:
            self.buffer[i] &= 255 - bit

    def fill_rect(self, x, y, w, h, c):
        x0, y0 = max(x, 0), max(y, 0)
        x1, y1 = min(x + w, self.width), min(y + h, self.height)
        if x0 >= x1 or y0 >= y1:
            return
        buf = self.buffer
        for page in range(y0 >> 3, ((y1 - 1) >> 3) + 1):
            top = max(y0 - page * 8, 0)
            bottom = min(y1 - page * 8, 8)
            mask = ((1 << (bottom - top)) - 1) << top
            base = page * self.width
            if c:
                for i in range(base + x0, base + x1):
                    buf[i] |= mask
            else:
                keep = 255 - mask
                for i in range(base + x0, base + x1):
                    buf[i] &= keep

    def hline(self, x, y, w, c):
        self.fill_rect(x, y, w, 1, c)

    def vline(self, x, y, h, c):
        self.fill_rect(x, y, 1, h, c)

    def rect(self, x, y, w, h, c, f=False):
        if f:
            self.fill_rect(x, y, w, h, c)
            return
        self.fill_rect(x, y, w, 1, c)
        self.fill_rect(x, y + h - 1, w, 1, c)
        self.fill_rect(x, y, 1, h, c)
        self.fill_rect(x + w - 1, y, 1, h, c)

    def line(self, x1, y1, x2, y2, c):
        # Bresenham's
        dx, dy = abs(x2 - x1), -abs(y2 - y1)
        sx = 1 if x1 < x2 else -1
        sy = 1 if y1 < y2 else -1
        err = dx + dy
        while True:
            self.pixel(x1, y1, c)
            if x1 == x2 and y1 == y2:
                return
            e2 = 2 * err
            if e2 >= dy:
                err += dy
                x1 += sx
            if e2 <= dx:
                err += dx
                y1 += sy

    def text(self, s, x, y, c=1):
        w, buf, pages = self.width, self.buffer, self.pages
        page, shift = y >> 3, y & 7             # (y < 0: page -1 is left out)
        for ch in s:
            n = ord(ch) - 32
            if n < 0 or n > 94:
                n = 31                          # '?'
            for k in range(5):
                bits = _FONT[n * 5 + k]
                cx = x + 1 + k
                if bits and 0 <= cx < w:
                    # a column of 8 pixels: over one page or two
                    for p, m in ((page, (bits << shift) & 255), (page + 1, bits >> (8 - shift))):
                        if m and 0 <= p < pages:
                            if c:
                                buf[p * w + cx] |= m
                            else:
                                buf[p * w + cx] &= 255 - m
            x += 8

    def scroll(self, dx, dy):
        # Moves the picture; what it uncovers keeps its old pixels. Sideways
        # and by 8, 16, ... rows it's quick
        w, buf, pages = self.width, self.buffer, self.pages
        if dx and abs(dx) < w:
            for p in range(pages):
                a = p * w
                row = buf[a:a + w]
                if dx > 0:
                    buf[a + dx:a + w] = row[:w - dx]
                else:
                    buf[a:a + w + dx] = row[-dx:]
        if dy and abs(dy) < self.height:
            q, s = abs(dy) >> 3, abs(dy) & 7
            if not s:
                # by whole pages (8 rows): rows of bytes move
                for p in (range(pages - 1, q - 1, -1) if dy > 0 else range(pages - q)):
                    src = (p - q if dy > 0 else p + q) * w
                    buf[p * w:p * w + w] = buf[src:src + w]
                return
            # (other rows: each byte, slower: 0.7 s for 128x64 on an ESP32)
            for x in range(w):
                if dy > 0:
                    for p in range(pages - 1, q - 1, -1):
                        v = buf[(p - q) * w + x] << s
                        if s:
                            v |= (buf[(p - q - 1) * w + x] >> (8 - s)) if p > q else buf[p * w + x] & ((1 << s) - 1)
                        buf[p * w + x] = v & 255
                else:
                    for p in range(pages - q):
                        v = buf[(p + q) * w + x] >> s
                        if s:
                            v |= ((buf[(p + q + 1) * w + x] << (8 - s)) & 255) if p + q + 1 < pages else buf[p * w + x] & (255 << (8 - s)) & 255
                        buf[p * w + x] = v & 255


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
