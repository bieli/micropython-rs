# machine on a PC: the boards' classes over the PC's own hardware (see
# micropython-pc/src/devices.rs), so their scripts drive a Raspberry Pi's
# header, a USB-I2C adapter or a serial port unchanged:
#
#   from machine import Pin, I2C, SPI, UART
#   led = Pin(17, Pin.OUT)          # gpiochip0's line 17 (a Pi's GPIO17)
#   btn = Pin('GPIO27', Pin.IN, Pin.PULL_UP)    # a line by its name
#   btn.irq(lambda p: print('pressed'), Pin.IRQ_FALLING)
#   i2c = I2C(1)                    # /dev/i2c-1
#   print(i2c.scan())
#   spi = SPI(0, baudrate=1000000)  # /dev/spidev0.0 (SPI('0.1'): CE1)
#   uart = UART('/dev/ttyUSB0', 115200, timeout=1000)
#
# Linux's drivers own the buses: I2C's pins and clock, SPI's pins and chip
# select are theirs (scl=, sda=, freq=, sck=, ... are accepted and left).
# GPIO, I2C and SPI need Linux; serial ports Linux or macOS. A device the
# user may not open is an OSError naming the group to join.
#
# ADC is the TTGO T-Display's, simulated (src/analog.rs), so its voltmeter
# runs on any PC: pins 36 and 39, and 34 (half the battery's voltage); the
# window sets each input's signal. Pin(36) only names a pin until it's used.

import _hw


def _ok(r):
    # A device function's result, or its error raised: -errno
    if isinstance(r, int) and r < 0:
        raise OSError(-r, _hw.error(-r))
    return r


# The callbacks of Pin.irq(), by the line's handle: (callback, the Pin)
_callbacks = {}


def _event(n):
    # Called by the interpreter for each edge (see _irq_handler)
    entry = _callbacks.get(n)
    if entry is not None:
        entry[0](entry[1])


def _pin(pin):
    # A Pin object or a pin number
    if isinstance(pin, Pin):
        return pin._id
    return pin


class Pin:
    IN = 1
    OUT = 3
    OPEN_DRAIN = 7
    PULL_UP = 2
    PULL_DOWN = 1
    IRQ_RISING = 1
    IRQ_FALLING = 2
    IRQ_LOW_LEVEL = 4
    IRQ_HIGH_LEVEL = 5

    # id: a line of gpiochip0 (17), a line's name ('GPIO17'), or
    # 'gpiochip4:17'. The line is the script's from its first use.
    def __init__(self, id, mode=-1, pull=-1, value=None):
        self._id = id
        self._h = 0
        self.init(mode, pull, value)

    def init(self, mode=-1, pull=-1, value=None):
        if mode not in (-1, Pin.IN, Pin.OUT, Pin.OPEN_DRAIN):
            raise ValueError('invalid pin mode')
        if mode == -1 and pull == -1 and value is None:
            return
        v = -1 if value is None else (1 if value else 0)
        self._h = _ok(_hw.gpio_open(self._id, mode, pull, v))

    def _line(self):
        if not self._h:
            self._h = _ok(_hw.gpio_open(self._id, -1, -1, -1))
        return self._h

    def value(self, v=None):
        if v is None:
            return _ok(_hw.gpio_read(self._line()))
        _ok(_hw.gpio_write(self._line(), 1 if v else 0))

    def __call__(self, v=None):
        return self.value(v)

    def on(self):
        self.value(1)

    def off(self):
        self.value(0)

    def toggle(self):
        self.value(1 - self.value())

    def irq(self, handler=None, trigger=3, priority=1, wake=None, hard=False):
        # handler(pin) runs soon after the edge (trigger: IRQ_RISING,
        # IRQ_FALLING, or both, the default), between statements and in
        # sleeps, as MicroPython's soft interrupts; the line becomes an input
        h = self._line()
        if handler is None:
            _ok(_hw.gpio_irq(h, 0))
            _callbacks.pop(h, None)
            return
        if trigger not in (1, 2, 3):
            raise ValueError('only IRQ_RISING and IRQ_FALLING (no level triggers)')
        _callbacks[h] = (handler, self)
        _irq_handler(_event)
        _ok(_hw.gpio_irq(h, trigger))

    def __repr__(self):
        return 'Pin(%s)' % repr(self._id)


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


def _mem(memaddr, addrsize):
    # A register address as the bytes sent before reading or writing it
    if addrsize == 16:
        return bytes([memaddr >> 8 & 255, memaddr & 255])
    return bytes([memaddr & 255])


class I2C:
    # id: the bus, /dev/i2c-<id> (or the device's path)
    def __init__(self, id, scl=None, sda=None, freq=400000, timeout=None):
        self._h = _ok(_hw.i2c_open(id))

    def scan(self):
        return _ok(_hw.i2c_scan(self._h))

    def readfrom(self, addr, nbytes, stop=True):
        return _ok(_hw.i2c_read(self._h, addr, nbytes))

    def readfrom_into(self, addr, buf, stop=True):
        buf[:] = _ok(_hw.i2c_read(self._h, addr, len(buf)))

    def writeto(self, addr, buf, stop=True):
        return _ok(_hw.i2c_write(self._h, addr, buf))

    def readfrom_mem(self, addr, memaddr, nbytes, addrsize=8):
        return _ok(_hw.i2c_write_read(self._h, addr, _mem(memaddr, addrsize), nbytes))

    def readfrom_mem_into(self, addr, memaddr, buf, addrsize=8):
        buf[:] = _ok(_hw.i2c_write_read(self._h, addr, _mem(memaddr, addrsize), len(buf)))

    def writeto_mem(self, addr, memaddr, buf, addrsize=8):
        _ok(_hw.i2c_write(self._h, addr, _mem(memaddr, addrsize) + buf))


class SoftI2C(I2C):
    def __init__(self, scl=None, sda=None, freq=400000, timeout=None):
        raise ValueError("Linux's drivers drive I2C: I2C(bus), e.g. I2C(1) for /dev/i2c-1")


class UART:
    # id: the port's name ('/dev/ttyUSB0', '/dev/ttyACM0', macOS's
    # '/dev/cu.usbserial-...'). Keyword arguments as in MicroPython: timeout
    # (ms; tx, rx, timeout_char, rxbuf, ... are accepted and left)
    def __init__(self, id, baudrate=115200, bits=8, parity=None, stop=1, **kw):
        if isinstance(id, int):
            raise ValueError("a PC's serial port goes by its name: UART('/dev/ttyUSB0')")
        self._id = id
        self._h = 0
        self._buf = b''
        self.init(baudrate, bits, parity, stop, **kw)

    def init(self, baudrate=115200, bits=8, parity=None, stop=1, **kw):
        if bits != 8 or parity is not None or stop != 1:
            raise ValueError('only 8 data bits, no parity, 1 stop bit')
        self._timeout = kw.get('timeout', 0)
        self._h = _ok(_hw.uart_open(self._id, baudrate))

    def write(self, buf):
        return _ok(_hw.uart_write(self._h, buf))

    def read(self, nbytes=512):
        data = self._buf
        self._buf = b''
        if len(data) < nbytes:
            data += _ok(_hw.uart_read(self._h, nbytes - len(data), self._timeout))
        else:
            self._buf = data[nbytes:]
            data = data[:nbytes]
        return data if data else None

    def readinto(self, buf, nbytes=None):
        data = self.read(len(buf) if nbytes is None else min(nbytes, len(buf)))
        if not data:
            return None
        buf[:len(data)] = data
        return len(data)

    def readline(self):
        while b'\n' not in self._buf:
            more = _ok(_hw.uart_read(self._h, 512, self._timeout))
            if not more:
                break
            self._buf += more
        end = self._buf.find(b'\n') + 1
        if end == 0:
            end = len(self._buf)
        line = self._buf[:end]
        self._buf = self._buf[end:]
        return line if line else None

    def any(self):
        return len(self._buf) + _ok(_hw.uart_any(self._h))


class SPI:
    MSB = 0
    LSB = 1

    # id: the bus, /dev/spidev<id>.0 ('B.C': bus B, chip select C; or a
    # path). Keyword arguments as in MicroPython: polarity, phase, bits,
    # firstbit (sck, mosi, miso are accepted and left)
    def __init__(self, id, baudrate=1000000, **kw):
        self._id = id
        self.init(baudrate, **kw)

    def init(self, baudrate=1000000, **kw):
        if kw.get('bits', 8) != 8 or kw.get('firstbit', SPI.MSB) != SPI.MSB:
            raise ValueError('only 8 bits, MSB first')
        mode = kw.get('polarity', 0) * 2 + kw.get('phase', 0)
        self._h = _ok(_hw.spi_open(self._id, baudrate, mode))

    def read(self, nbytes, write=0):
        return _ok(_hw.spi_xfer(self._h, bytes([write]) * nbytes))

    def readinto(self, buf, write=0):
        buf[:] = _ok(_hw.spi_xfer(self._h, bytes([write]) * len(buf)))

    def write(self, buf):
        _ok(_hw.spi_xfer(self._h, buf))

    def write_readinto(self, write_buf, read_buf):
        # The bytes read while write_buf is written (read_buf, as long, may be it)
        read_buf[:] = _ok(_hw.spi_xfer(self._h, write_buf))

    def write_read(self, buf):
        # The bytes read while buf is written, returned (write_readinto
        # puts them in a bytearray)
        return _ok(_hw.spi_xfer(self._h, buf))


class SoftSPI(SPI):
    def __init__(self, baudrate=500000, **kw):
        raise ValueError("Linux's drivers drive SPI: SPI(bus), e.g. SPI(0) for /dev/spidev0.0")
