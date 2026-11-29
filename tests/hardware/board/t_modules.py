# The board's own modules, where the build has them: display (TTGO), vga,
# mic and imu (XIAO MG24 Sense), network (Wi-Fi)

try:
    import display
    display.fill(display.BLACK)
    display.fill_rect(0, 0, 20, 10, display.RED)
    display.text(0, 20, 'hwtest', display.WHITE)
    check('display: draw', display.WIDTH == 240 and display.HEIGHT == 135)
except Exception as e:
    done('display', e)

try:
    import vga
    vga.init()
    falls, high, n = vga.probe(17, 500)
    check('vga HSYNC 31.45 kHz', abs(falls * 2 - 31446) < 300, '%d Hz' % (falls * 2))
    falls, high, n = vga.probe(15, 1000)
    check('vga VSYNC 60 Hz', 58 <= falls <= 61, '%d Hz' % falls)
    vga.fill(vga.BLUE)
    vga.fill_rect(10, 10, 20, 20, vga.RED)
    check('vga draw and read back', vga.get_pixel(15, 15) == vga.RED and vga.get_pixel(0, 0) == vga.BLUE)
    check('vga row()', len(vga.row(0)) == vga.WIDTH)
    vga.deinit()
except Exception as e:
    done('vga', e)

try:
    import mic
    rms, peak, dc = mic.level(100)
    check('mic.level(): bias and quiet', 300 <= dc <= 900 and rms < 200, '%.0f mV bias, %.1f mV rms' % (dc, rms))
    check('mic.record(800)', len(mic.record(800)) == 1600)
    check('mic.rate()', 15900 <= mic.rate() <= 16100, str(mic.rate()))
    mic.off()
except Exception as e:
    done('mic', e)

try:
    import imu
    ax, ay, az, gx, gy, gz = imu.read()
    g = (ax * ax + ay * ay + az * az) ** 0.5
    check('imu.read(): gravity', 0.8 <= g <= 1.2, '%.2f g' % g)
    check('imu.temperature()', 0 < imu.temperature() < 60, '%.1f C' % imu.temperature())
except Exception as e:
    done('imu', e)

if 'wifi' in FEATURES:
    try:
        import network
        w = network.WLAN(network.STA_IF)
        w.active(True)
        t0 = time.ticks_ms()
        nets = w.scan()
        check('Wi-Fi scan', isinstance(nets, list), '%d networks in %d ms' % (len(nets), ms_since(t0)))
    except Exception as e:
        done('wifi', e)
else:
    skip('wifi', 'no wifi in this build')
