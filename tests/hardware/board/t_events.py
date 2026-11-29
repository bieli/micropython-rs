# Timers and pin interrupts: callbacks run while the script sleeps
from machine import Timer, Pin

count = [0, 0, 0]


def tick(t):
    count[0] += 1


def once(t):
    count[1] += 1


def edge(p):
    count[2] += 1


try:
    t = Timer(0)
    t.init(period=10, mode=Timer.PERIODIC, callback=tick)
    time.sleep_ms(500)
    t.deinit()
    check('Timer periodic 10 ms for 0.5 s', 40 <= count[0] <= 65, '%d callbacks' % count[0])
except Exception as e:
    done('timer periodic', e)

try:
    t = Timer(1)
    t.init(period=50, mode=Timer.ONE_SHOT, callback=once)
    time.sleep_ms(300)
    t.deinit()
    check('Timer one-shot 50 ms', count[1] == 1, '%d callbacks' % count[1])
except Exception as e:
    done('timer one-shot', e)

try:
    pin = Pin(PIN, Pin.OUT)
    pin.off()
    pin.irq(edge, Pin.IRQ_RISING | Pin.IRQ_FALLING)
    for i in range(10):
        pin.toggle()
        time.sleep_ms(5)
    time.sleep_ms(50)
    pin.irq(None)
    check('Pin(%d).irq on its own output: 10 edges' % PIN, count[2] == 10, '%d callbacks' % count[2])
except Exception as e:
    done('pin irq', e)
