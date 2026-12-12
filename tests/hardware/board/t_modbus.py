# The Modbus TCP server's functions (lan_modbus_*, the W5500-EVB-Pico),
# without a client: micropython-rp2040/tools/modbus_test.py is one
import time
try:
    lan_active(1)
    n = lan_modbus_start(1502, 2)
    check('modbus: start', n == 2, '%d clients' % n)
    lan_modbus_set(3, 3999, -2)
    lan_modbus_write(4, 10, b'\x01\x02\x03\x04')
    check('modbus: registers', lan_modbus_get(3, 3999) == 65534 and lan_modbus_get(4, 11) == 0x0304 and lan_modbus_read(4, 10, 2) == b'\x01\x02\x03\x04')
    lan_modbus_set(1, 1999, 1)
    lan_modbus_write(2, 3, b'\xff')
    check('modbus: bits', lan_modbus_get(1, 1999) == 1 and lan_modbus_read(2, 0, 16) == b'\xf8\x07')
    bad = 0
    for table, address in ((1, 2000), (4, 4000), (5, 0)):
        try:
            lan_modbus_get(table, address)
        except ValueError:
            bad += 1
    check('modbus: bad addresses are ValueError', bad == 3)
    t0 = time.ticks_ms()
    n = lan_modbus_poll(100)
    dt = ms_since(t0)
    check('modbus: poll', n == 0 and 100 <= dt < 130, '%d ms' % dt)
    lan_modbus_stop()
    try:
        lan_modbus_poll(0)
        check('modbus: stop', False)
    except OSError:
        check('modbus: stop', True)
except Exception as e:
    done('modbus', e)
