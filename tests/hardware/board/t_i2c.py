# I2C on the default bus: a scan, and an absent device raises OSError
from machine import I2C

try:
    found = list(i2c_scan())
    check('i2c_scan()', all(0x08 <= a <= 0x77 for a in found), str([hex(a) for a in found]))
    absent = 0x0B
    while absent in found:
        absent += 1
    kind = None
    try:
        i2c_read(absent, 1)
    except Exception as e:
        kind = type(e).__name__
    check('reading an absent device (0x%02x) raises OSError' % absent, kind == 'OSError', str(kind))
    check('I2C(0).scan() agrees', sorted(I2C(0).scan()) == sorted(found))
except Exception as e:
    done('i2c', e)
