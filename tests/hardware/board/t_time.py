# time: sleeps, ticks, the wall clock (RTC), gmtime/mktime
import machine

try:
    t0, u0 = time.ticks_ms(), time.ticks_us()
    time.sleep_ms(200)
    dt, du = ms_since(t0), time.ticks_diff(time.ticks_us(), u0)
    check('time.sleep_ms(200)', 195 <= dt <= 260, '%d ms' % dt)
    check('ticks_us agrees with ticks_ms', abs(du / 1000 - dt) <= 3, '%d us for %d ms' % (du, dt))
    t0 = time.ticks_ms()
    time.sleep(0.25)
    dt = ms_since(t0)
    check('time.sleep(0.25)', 245 <= dt <= 320, '%d ms' % dt)
    u0 = time.ticks_us()
    time.sleep_us(1500)
    du = time.ticks_diff(time.ticks_us(), u0)
    check('time.sleep_us(1500)', 1500 <= du <= 4000, '%d us' % du)
    check('ticks_add / ticks_diff', time.ticks_diff(time.ticks_add(1000, 234), 1000) == 234)
except Exception as e:
    done('sleeps', e)

try:
    rtc = machine.RTC()
    rtc.datetime((2026, 11, 28, 5, 12, 34, 56, 0))
    d = rtc.datetime()
    check('RTC.datetime() set and read', d[:3] == (2026, 11, 28) and d[4:6] == (12, 34), str(d))
    t = time.time()
    time.sleep(1.1)
    check('time.time() advances', time.time() - t in (1, 2), '%d s' % (time.time() - t))
    g = time.gmtime(t)
    check('gmtime / mktime round trip', time.mktime(g) == t, str(g))
    check('gmtime(0) is 2000-01-01', time.gmtime(0)[:3] == (2000, 1, 1), str(time.gmtime(0)))
except Exception as e:
    done('clock', e)
