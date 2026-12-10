# bluetooth (also ubluetooth): MicroPython's BLE class for scanning, in
# Python on top of the firmware's ble_* functions (the `ble` feature).
#
#   import bluetooth
#   ble = bluetooth.BLE()
#   ble.active(True)
#   def irq(event, data):
#       if event == 5:                   # _IRQ_SCAN_RESULT
#           addr_type, addr, adv_type, rssi, adv_data = data
#           print(bytes(addr).hex(), rssi)
#       elif event == 6:                 # _IRQ_SCAN_DONE
#           print('done')
#   ble.irq(irq)
#   ble.gap_scan(5000, 30000, 30000)     # 5 s, listening all the time
#
# As on MicroPython, the handler runs soon after a report comes: between the
# script's statements and while it sleeps (sleep_ms); machine.disable_irq()
# holds it back (for drawing, say) until machine.enable_irq(). data's addr and
# adv_data are bytes (MicroPython gives memoryviews: bytes(x) works on both).
# Each device is reported once per scan (the controller filters duplicates):
# scan again for fresh RSSI values.
#
#   ble.gap_advertise(500000, b'\x02\x01\x06\x05\x09TTGO')   # "TTGO", every 0.5 s
#   ble.gap_advertise(None)                                     # stop
#
# Advertising is non-connectable (connectable= is ignored), every 100 ms at
# the most often; resp_data answers scanners' requests.
#
# As a central (MicroPython's events 7-19):
#   ble.gap_connect(1, addr)                       # -> 7: (conn, addr_type, addr)
#   ble.gattc_discover_services(conn)              # -> 9: (conn, start, end, UUID), 10
#   ble.gattc_discover_characteristics(conn, s, e) # -> 11: (conn, end, value, props, UUID), 12
#   ble.gattc_read(conn, value_handle)             # -> 15: (conn, handle, data), 16
#   ble.gattc_write(conn, value_handle, b'..', 1)  # -> 17; notifications 18, indications 19
# One connection, one operation at a time; values up to 22 bytes (ATT's
# default MTU); no pairing. Not yet: a GATT server (gatts_*), connectable
# advertising.

import machine

_IRQ_SCAN_RESULT = 5
_IRQ_SCAN_DONE = 6
# The event number the firmware gives BLE (pins are 0-39, timers 100-107)
_EVENT = 200

FLAG_READ = 0x0002
FLAG_WRITE_NO_RESPONSE = 0x0004
FLAG_WRITE = 0x0008
FLAG_NOTIFY = 0x0010
FLAG_INDICATE = 0x0020

class BLE:
    # One radio: every BLE() shares the handler
    _handler = None

    def active(self, on=None):
        if on is None:
            return bool(ble_active())
        return bool(ble_active(1 if on else 0))

    def irq(self, handler):
        BLE._handler = handler
        if handler is None:
            ble_irq(0)
            machine._callbacks.pop(_EVENT, None)
            return
        # (machine._event takes the events and calls the handler)
        machine._callbacks[_EVENT] = (handler, None)
        _irq_handler(machine._event)
        ble_irq(1)

    def gap_scan(self, duration_ms, interval_us=1280000, window_us=11250, active=False):
        # duration_ms None: stop; 0: scan until stopped
        if duration_ms is None:
            ble_scan(-1, 0, 0, 0)
            return
        if not self.active():
            raise OSError(1, 'EPERM')
        ble_scan(duration_ms, interval_us, window_us, 1 if active else 0)

    def gap_advertise(self, interval_us, adv_data=None, resp_data=None, connectable=True):
        # interval_us None: stop; data None: the last call's. Always
        # non-connectable here (no connections yet): `connectable` is taken
        # and ignored; at least every 100 ms
        if interval_us is None:
            if self.active():
                ble_advertise(-1, b'', 0, b'', 0)
            return
        if not self.active():
            raise OSError(1, 'EPERM')
        ble_advertise(interval_us,
                      b'' if adv_data is None else bytes(adv_data), 0 if adv_data is None else 1,
                      b'' if resp_data is None else bytes(resp_data), 0 if resp_data is None else 1)

    def gap_connect(self, addr_type, addr, scan_duration_ms=2000, *args):
        # _IRQ_PERIPHERAL_CONNECT (7): (conn, addr_type, addr) once
        # connected; _IRQ_PERIPHERAL_DISCONNECT (8) with conn 65535 if not
        # within scan_duration_ms. One connection at a time
        if not self.active():
            raise OSError(1, 'EPERM')
        ble_connect(addr_type, bytes(addr), scan_duration_ms)

    def gap_disconnect(self, conn):
        return bool(ble_disconnect(conn))

    # The GATT client: one operation at a time per connection (wait for
    # its _DONE event before the next: else OSError)
    def gattc_discover_services(self, conn, uuid=None):
        ble_gattc(0, conn, 1, 65535, _uuid_bytes(uuid))

    def gattc_discover_characteristics(self, conn, start_handle, end_handle, uuid=None):
        ble_gattc(1, conn, start_handle, end_handle, _uuid_bytes(uuid))

    def gattc_read(self, conn, value_handle):
        ble_gattc(2, conn, value_handle, 0, b'')

    def gattc_write(self, conn, value_handle, data, mode=0):
        # mode 0: without a response (no event), 1: _IRQ_GATTC_WRITE_DONE
        ble_gattc(4 if mode else 3, conn, value_handle, 0, bytes(data))

    def config(self, *names, **kw):
        if kw:
            raise ValueError('unknown config param')
        values = []
        for name in names:
            if name == 'mac':
                values.append((0, ble_mac()))
            elif name == 'gap_name':
                values.append(b'micropython-rs')
            elif name == 'rxbuf':
                values.append(32)
            else:
                raise ValueError('unknown config param')
        if len(values) == 1:
            return values[0]
        return tuple(values)


def _uuid_bytes(uuid):
    if uuid is None:
        return b''
    if not isinstance(uuid, UUID):
        uuid = UUID(uuid)
    return uuid._b


class UUID:
    # A 16-bit UUID (an int, or 2 bytes) or a 128-bit one (a string
    # 'xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx', or 16 bytes, little-endian
    # as GATT sends them)
    def __init__(self, value):
        if isinstance(value, UUID):
            self._b = value._b
        elif isinstance(value, int):
            if not 0 <= value <= 0xFFFF:
                raise ValueError('invalid UUID')
            self._b = bytes([value & 0xFF, value >> 8])
        elif isinstance(value, str):
            import binascii
            digits = binascii.unhexlify(value.replace('-', ''))
            if len(digits) != 16:
                raise ValueError('invalid UUID')
            self._b = bytes([digits[15 - i] for i in range(16)])
        else:
            self._b = bytes(value)
            if len(self._b) not in (2, 4, 16):
                raise ValueError('invalid UUID')

    def __eq__(self, other):
        if isinstance(other, UUID):
            return self._b == other._b
        if isinstance(other, int):
            return len(self._b) == 2 and self._b[0] | self._b[1] << 8 == other
        return False

    def __repr__(self):
        b = self._b
        if len(b) == 2:
            return 'UUID(0x%04x)' % (b[0] | b[1] << 8)
        h = ''.join(['%02x' % b[len(b) - 1 - i] for i in range(len(b))])
        if len(b) == 16:
            h = '%s-%s-%s-%s-%s' % (h[:8], h[8:12], h[12:16], h[16:20], h[20:])
        return "UUID('%s')" % h
