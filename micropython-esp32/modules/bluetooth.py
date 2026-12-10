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
# the most often; resp_data answers scanners' requests. Not yet:
# connections, GATT, UUID (gap_connect, gatts_*, gattc_*).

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

