# BLE thermometer relay, on the nice!nano (nRF52840): listens to the
# Bluetooth thermometers around and passes their readings on, over the air
# and as text. Put it between the sensors and a receiver too far from them.
#
# Over the air: every ROTATE_MS the next sensor's reading is advertised in
# pvvx's format (service data 0x181A with the sensor's MAC, temperature,
# humidity, battery; its name too), from an address of its own: the sensor's
# MAC with the top two bits set (a4:c1:38:e9:76:99 -> e4:c1:38:e9:76:99). A
# TTGO running micropython-esp32/scripts/ble_thermometers.py (FEATURES=tft,ble)
# shows it under the sensor's MAC ("relay" in its row), as Home Assistant's
# and other pvvx readers would.
#
# As text, one JSON line per new reading:
#
#   {"mac": "a4:c1:38:e9:76:99", "name": "ATC_E97699", "type": "ATC",
#    "temp": 21.40, "hum": 48.0, "batt": 83, "mv": 2953, "rssi": -48}
#
# (a value the sensor doesn't send is null)
#   - on USB (the REPL's port), each new reading: a PC reads them there;
#   - on the UART (TX = D1, RX = D0, 115200 baud), when asked: a line "?"
#     gets the next new reading, or "." when there's none; "*" queues every
#     sensor again (answered "."). One line per question, so the other
#     side's receive buffer never overflows (the ESP32's holds 128 bytes).
#
# Formats read (all advertisements, nothing to pair or connect):
#   ATC1441 and pvvx custom firmware   service data 0x181A (Xiaomi LYWSD03MMC
#                                      and others flashed with ATC/pvvx)
#   BTHome v2, unencrypted             service data 0xFCD2 (pvvx, Shelly...)
#   Xiaomi MiBeacon, unencrypted       service data 0xFE95 (LYWSDCGQ, ...)
#   Govee H5072/H5075/H5101...         manufacturer data 0xEC88
# A stock LYWSD03MMC encrypts its readings (they're read over a connection,
# which this firmware doesn't make): flash it with pvvx's firmware (from a
# browser: pvvx.github.io/ATC_MiThermometer/TelinkMiFlasher.html).
#
# A reading is sent when it changes, and at least every RESEND_S; a sensor
# not heard for FORGET_S is forgotten. Make it the board's boot program:
#   python3 ../micropython-esp32/tools/mpy.py save scripts/ble_relay.py
import bluetooth
import time
from machine import UART, Pin

BAUD = 115200
SCAN_MS = 30000           # a scan's length (each one forgets the duplicates)
RESEND_S = 300
FORGET_S = 600
MAX_SENSORS = 24
RELAY = True              # advertise the readings
ROTATE_MS = 300           # each sensor's turn on the air

uart = UART(1, BAUD, tx=D1, rx=D0, timeout=0)
led = Pin(LED, Pin.OUT)

# Per address (bytes): [name, type, temp, hum, batt, mv, rssi, heard (ticks_ms),
# sent (ticks_ms or None), line waiting, advertisement and scan response
# not decoded yet, the relay's frame counter]
S_NAME = 0
S_TYPE = 1
S_TEMP = 2
S_HUM = 3
S_BATT = 4
S_MV = 5
S_RSSI = 6
S_HEARD = 7
S_SENT = 8
S_WAIT = 9
S_ADV = 10
S_RSP = 11
S_COUNT = 12
sensors = {}
waiting = []              # addresses with a line to send, oldest first
scanning = [False]


def irq(event, data):
    # Only stores what came (decoded in the main loop)
    if event == 5:
        addr_type, addr, adv_type, rssi, adv = data
        addr = bytes(addr)
        s = sensors.get(addr)
        if s is None:
            if len(sensors) >= MAX_SENSORS:
                return
            s = ['', '', None, None, None, None, 0, 0, None, False, None, None, 0]
            sensors[addr] = s
        s[S_RSSI] = rssi
        s[S_HEARD] = time.ticks_ms()
        if adv_type == 4:
            s[S_RSP] = bytes(adv)
        else:
            s[S_ADV] = bytes(adv)
    elif event == 6:
        scanning[0] = False


def s16(lo, hi):
    v = lo | hi << 8
    return v - 65536 if v & 0x8000 else v


def decode(s, adv):
    # The name and the readings in advertising data, into the sensor's entry
    i = 0
    while i + 1 < len(adv):
        n = adv[i]
        if n == 0 or i + 1 + n > len(adv):
            return
        kind = adv[i + 1]
        d = adv[i + 2:i + 1 + n]
        i += 1 + n
        if kind == 0x09 or (kind == 0x08 and not s[S_NAME]):
            name = ''
            for b in d:
                name += chr(b) if 32 <= b <= 126 and b != 34 and b != 92 else '?'
            s[S_NAME] = name
        elif kind == 0x16 and len(d) >= 2:
            uuid = d[0] | d[1] << 8
            p = d[2:]
            if uuid == 0x181A and len(p) == 13:
                # ATC1441: MAC, temperature (0.1 C, big-endian), humidity,
                # battery %, battery mV (big-endian), frame counter
                s[S_TYPE] = 'ATC'
                s[S_TEMP] = s16(p[7], p[6]) / 10
                s[S_HUM] = p[8]
                s[S_BATT] = p[9]
                s[S_MV] = p[10] << 8 | p[11]
            elif uuid == 0x181A and len(p) >= 15:
                # pvvx: MAC, temperature (0.01 C), humidity (0.01 %),
                # battery mV, battery %, counter, flags (little-endian)
                s[S_TYPE] = 'pvvx'
                s[S_TEMP] = s16(p[6], p[7]) / 100
                s[S_HUM] = (p[8] | p[9] << 8) / 100
                s[S_MV] = p[10] | p[11] << 8
                s[S_BATT] = p[12]
            elif uuid == 0xFCD2 and len(p) >= 1:
                # BTHome v2: a device byte (bit 0: encrypted), then objects
                if p[0] & 1:
                    s[S_TYPE] = 'BTHome, encrypted'
                    continue
                s[S_TYPE] = 'BTHome'
                j = 1
                while j + 1 < len(p):
                    obj = p[j]
                    if obj in (0x00, 0x01, 0x09, 0x2E, 0x3A):
                        if obj == 0x01:
                            s[S_BATT] = p[j + 1]
                        elif obj == 0x2E:
                            s[S_HUM] = p[j + 1]
                        j += 2
                    elif obj in (0x02, 0x03, 0x0C, 0x45) and j + 2 < len(p):
                        v = p[j + 1] | p[j + 2] << 8
                        if obj == 0x02:
                            s[S_TEMP] = s16(p[j + 1], p[j + 2]) / 100
                        elif obj == 0x45:
                            s[S_TEMP] = s16(p[j + 1], p[j + 2]) / 10
                        elif obj == 0x03:
                            s[S_HUM] = v / 100
                        else:
                            s[S_MV] = v
                        j += 3
                    else:
                        break       # an object this doesn't know: its size neither
            elif uuid == 0xFE95 and len(p) >= 5:
                # Xiaomi MiBeacon: frame control, product, counter, then
                # (by the flags) the MAC, capabilities and one object
                fc = p[0] | p[1] << 8
                if fc & 0x08 or not fc & 0x40:
                    if not s[S_TYPE]:
                        s[S_TYPE] = 'Xiaomi, encrypted'
                    continue
                j = 5
                if fc & 0x10:
                    j += 6
                if fc & 0x20:
                    j += 1
                if j + 3 > len(p):
                    continue
                obj = p[j] | p[j + 1] << 8
                v = p[j + 3:j + 3 + p[j + 2]]
                s[S_TYPE] = 'Xiaomi'
                if obj == 0x1004 and len(v) >= 2:
                    s[S_TEMP] = s16(v[0], v[1]) / 10
                elif obj == 0x1006 and len(v) >= 2:
                    s[S_HUM] = (v[0] | v[1] << 8) / 10
                elif obj == 0x100A and len(v) >= 1:
                    s[S_BATT] = v[0]
                elif obj == 0x100D and len(v) >= 4:
                    s[S_TEMP] = s16(v[0], v[1]) / 10
                    s[S_HUM] = (v[2] | v[3] << 8) / 10
        elif kind == 0xFF and len(d) >= 7 and d[0] == 0x88 and d[1] == 0xEC:
            # Govee: temperature and humidity packed in 3 bytes, battery %
            v = d[3] << 16 | d[4] << 8 | d[5]
            negative = v & 0x800000
            v &= 0x7FFFFF
            s[S_TYPE] = 'Govee'
            s[S_TEMP] = -(v // 1000) / 10 if negative else (v // 1000) / 10
            s[S_HUM] = (v % 1000) / 10
            s[S_BATT] = d[6]


def num(v, fmt):
    return 'null' if v is None else fmt % v


def line(addr):
    s = sensors[addr]
    mac = ':'.join(['%02x' % b for b in addr])
    return ('{"mac": "%s", "name": "%s", "type": "%s", "temp": %s, "hum": %s, '
            '"batt": %s, "mv": %s, "rssi": %d}\n' % (
                mac, s[S_NAME], s[S_TYPE], num(s[S_TEMP], '%.2f'), num(s[S_HUM], '%.1f'),
                num(s[S_BATT], '%d'), num(s[S_MV], '%d'), s[S_RSSI]))


def update():
    # Decodes what came; queues the sensors with new readings; forgets
    # the silent ones and the devices that aren't sensors
    now = time.ticks_ms()
    for addr in list(sensors):
        s = sensors[addr]
        if time.ticks_diff(now, s[S_HEARD]) > FORGET_S * 1000:
            del sensors[addr]
            continue
        if s[S_ADV] is None and s[S_RSP] is None:
            continue
        before = (s[S_NAME], s[S_TEMP], s[S_HUM], s[S_BATT], s[S_MV])
        for raw in (s[S_ADV], s[S_RSP]):
            if raw is not None:
                decode(s, raw)
        s[S_ADV] = None
        s[S_RSP] = None
        if s[S_TEMP] is None:
            if not s[S_TYPE]:
                del sensors[addr]       # a phone, a light...: not a sensor
            continue
        old = s[S_SENT] is not None and time.ticks_diff(now, s[S_SENT]) > RESEND_S * 1000
        if before != (s[S_NAME], s[S_TEMP], s[S_HUM], s[S_BATT], s[S_MV]) or s[S_SENT] is None or old:
            s[S_SENT] = now
            s[S_COUNT] = (s[S_COUNT] + 1) & 255
            text = line(addr)
            print(text, end='')
            if not s[S_WAIT]:
                s[S_WAIT] = True
                waiting.append(addr)


def answer():
    # The gateway's questions on the UART
    while uart.any():
        q = uart.readline()
        if not q:
            return
        q = q.strip()
        if q == b'*':
            for addr in sensors:
                s = sensors[addr]
                if s[S_TEMP] is not None and not s[S_WAIT]:
                    s[S_WAIT] = True
                    waiting.append(addr)
            uart.write(b'.\n')
        elif q == b'?':
            while waiting and waiting[0] not in sensors:
                waiting.pop(0)
            if waiting:
                addr = waiting.pop(0)
                sensors[addr][S_WAIT] = False
                led.value(1)
                uart.write(line(addr))
                led.value(0)
            else:
                uart.write(b'.\n')


def relay():
    # The next sensor's reading on the air, in pvvx's format: MAC (least
    # significant byte first), temperature (0.01 C), humidity (0.01 %),
    # battery mV, battery %, counter, flags; then its name, if it fits
    global turn
    macs = []
    for addr in sensors:
        if sensors[addr][S_TEMP] is not None:
            macs.append(addr)
    if not macs:
        if ble_advertising():
            ble.gap_advertise(None)
        return
    turn = (turn + 1) % len(macs)
    addr = macs[turn]
    s = sensors[addr]
    t = int(s[S_TEMP] * 100 + (0.5 if s[S_TEMP] >= 0 else -0.5)) & 0xFFFF
    h = int((s[S_HUM] or 0) * 100 + 0.5) & 0xFFFF
    mv = s[S_MV] or 0
    data = bytes([18, 0x16, 0x1A, 0x18, addr[5], addr[4], addr[3], addr[2], addr[1], addr[0],
                  t & 255, t >> 8, h & 255, h >> 8, mv & 255, mv >> 8 & 255,
                  s[S_BATT] or 0, s[S_COUNT], 0])
    name = s[S_NAME][:10]
    if name:
        data += bytes([len(name) + 1, 0x09]) + name.encode()
    ble_adv_address(addr)
    ble.gap_advertise(100000, data)


ble = bluetooth.BLE()
ble.active(True)
ble.irq(irq)
print('ble_relay: scanning; relaying %s; lines on USB and on the UART (TX D1, RX D0, %d baud)'
      % ('on' if RELAY else 'off', BAUD))
turn = 0
rotated = time.ticks_ms()
while True:
    if not scanning[0]:
        scanning[0] = True
        # all the time (30 ms on each channel), with scan requests: names
        ble.gap_scan(SCAN_MS, 30000, 30000, True)
    update()
    answer()
    if RELAY and time.ticks_diff(time.ticks_ms(), rotated) >= ROTATE_MS:
        rotated = time.ticks_ms()
        relay()
    time.sleep_ms(20)
