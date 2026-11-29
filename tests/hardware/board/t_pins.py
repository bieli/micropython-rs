# Pins: output read back, toggle, pull-up and pull-down, refused pins
from machine import Pin

try:
    pin = Pin(PIN, Pin.OUT)
    pin.on()
    a = pin.value()
    pin.off()
    b = pin.value()
    pin.toggle()
    c = pin.value()
    pin.off()
    check('Pin(%d) output reads back 1, 0, toggled 1' % PIN, (a, b, c) == (1, 0, 1), str((a, b, c)))
except Exception as e:
    done('outputs', e)

try:
    up = Pin(PIN, Pin.IN, Pin.PULL_UP).value()
    down = Pin(PIN, Pin.IN, Pin.PULL_DOWN).value()
    check('Pin(%d) pull-up 1, pull-down 0' % PIN, (up, down) == (1, 0), str((up, down)))
except Exception as e:
    done('pulls', e)

for bad in (BAD_PIN, 200):
    kind = None
    try:
        Pin(bad, Pin.OUT)
    except Exception as e:
        kind = type(e).__name__
    check('Pin(%d) refused (ValueError)' % bad, kind == 'ValueError', str(kind))
