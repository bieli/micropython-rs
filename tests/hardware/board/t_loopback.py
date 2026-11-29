# UART and SPI sending to themselves on one pin (no wires), where the chip
# can route a peripheral's output and input to the same pin
from machine import UART, SPI, Pin

if not LOOPBACK:
    skip('uart', "this chip can't use one pin for TX and RX (needs a jumper)")
    skip('spi', "this chip can't use one pin for MOSI and MISO (needs a jumper)")
else:
    try:
        u = UART(1, baudrate=115200, tx=Pin(PIN), rx=Pin(PIN), timeout=200)
        data = bytes(range(64))
        u.write(data)
        t0 = time.ticks_ms()
        while u.any() < len(data) and ms_since(t0) < 500:
            pass
        back = u.read(len(data))
        check('UART(1) loopback on Pin(%d), 64 bytes' % PIN, back == data, repr(back)[:60])
    except Exception as e:
        done('uart', e)
    try:
        sck, mo = (3, 5) if CHIP == 'mg24' else (PIN, PIN2)
        SPI(1, baudrate=1000000, sck=Pin(sck), mosi=Pin(mo), miso=Pin(mo))
        data = bytes([0x00, 0xA5, 0x5A, 0xFF, 0x01])
        back = spi_transfer(data)
        check('SPI loopback (MOSI = MISO)', back == data, repr(back))
    except Exception as e:
        done('spi', e)
