# BLE thermometers for the LilyGO TTGO T-Display (FEATURES=tft,ble): the
# temperature, humidity and battery of the Bluetooth sensors around, read
# from their advertisements (nothing to pair or connect), 3 to a page.
#
#   LEFT  button (GPIO0):  next page               (hold: previous page)
#   RIGHT button (GPIO35): Celsius / Fahrenheit    (hold: show / hide the
#                          sensors that send no readable values)
#
# Formats read (all advertisements, so the sensors keep their batteries):
#   ATC1441 and pvvx custom firmware   service data 0x181A (Xiaomi LYWSD03MMC
#                                      and others flashed with ATC/pvvx)
#   BTHome v2, unencrypted             service data 0xFCD2 (pvvx, Shelly...)
#   Xiaomi MiBeacon, unencrypted       service data 0xFE95 (LYWSDCGQ, ...);
#                                      encrypted ones (stock LYWSD03MMC
#                                      firmware) show as "encrypted"
#   Govee H5072/H5075/H5101...         manufacturer data 0xEC88
# Readings a nice!nano relays (micropython-nrf52/scripts/ble_relay.py: pvvx
# frames from an address of its own) show under the sensor, marked "relay".
#
# Like the BLE scanner (scripts/ble_scanner.py): scans of 5 s again and
# again; the irq handler only stores what came; the readings are decoded
# and drawn after each scan, with the callbacks held back. A sensor not
# heard for 2 minutes leaves the list.
# Make it start at every boot:  tools/mpy.py save scripts/ble_thermometers.py
import display
import buttons
import machine
import time
from display import WIDTH, HEIGHT, rgb

try:
    import bluetooth
except ImportError:
    print('ble thermometers: this firmware has no Bluetooth; flash it with: make flash FEATURES=tft,ble')
    display.fill(display.BLACK)
    display.font(2)
    display.text(8, 30, 'No Bluetooth in this', display.RED)
    display.text(8, 50, 'firmware. Flash it with', display.RED)
    display.font(1)
    display.text(8, 85, 'make flash FEATURES=tft,ble', display.YELLOW)
    while True:
        buttons.wait()

SCAN_MS = 5000
FORGET_MS = 120000
MAX_SENSORS = 20

TOP = 22
ROW_H = 37
ROWS = 3
ROW_BG = rgb(25, 35, 60)
DIM = display.GRAY

# Per sensor address: [name, format, temperature (C), humidity (%),
# battery (%), battery (mV), rssi, last heard (ticks_ms), advertisement
# and scan response not read yet, the MAC its 0x181A frames name]
S_NAME = 0
S_KIND = 1
S_TEMP = 2
S_HUM = 3
S_BATT = 4
S_MV = 5
S_RSSI = 6
S_SEEN = 7
S_RAW = 8
S_RESP = 9
S_MAC = 10
sensors = {}
scan_done = False

shown = []      # the addresses on screen: with readings first, by name
page = 0
fahrenheit = False
show_all = True
scans = 0


def irq(event, data):
    # Stores what came (no calls: little stack is left for a callback)
    global scan_done
    if event == 5:
        addr = data[1]
        s = sensors.get(addr)
        if s is None:
            if len(sensors) >= MAX_SENSORS:
                return
            s = ['', '', None, None, None, None, 0, 0, None, None, None]
            sensors[addr] = s
        s[S_RSSI] = data[3]
        s[S_SEEN] = time.ticks_ms()
        if data[2] == 4:
            s[S_RESP] = data[4]
        else:
            s[S_RAW] = data[4]
    elif event == 6:
        scan_done = True


def s16(lo, hi):
    # A signed 16-bit number from its two bytes
    v = lo | hi << 8
    return v - 65536 if v >= 32768 else v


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
                name += chr(b) if 32 <= b <= 126 else '?'
            s[S_NAME] = name
        elif kind == 0x16 and len(d) >= 2:
            uuid = d[0] | d[1] << 8
            p = d[2:]
            if uuid == 0x181A and len(p) == 13:
                # ATC1441: MAC, temperature (0.1 C, big-endian), humidity,
                # battery %, battery mV (big-endian), frame counter
                s[S_KIND] = 'ATC'
                s[S_MAC] = bytes(p[0:6])
                s[S_TEMP] = s16(p[7], p[6]) / 10
                s[S_HUM] = p[8]
                s[S_BATT] = p[9]
                s[S_MV] = p[10] << 8 | p[11]
            elif uuid == 0x181A and len(p) >= 15:
                # pvvx: MAC, temperature (0.01 C), humidity (0.01 %),
                # battery mV, battery %, counter, flags (little-endian)
                s[S_KIND] = 'pvvx'
                s[S_MAC] = bytes([p[5], p[4], p[3], p[2], p[1], p[0]])
                s[S_TEMP] = s16(p[6], p[7]) / 100
                s[S_HUM] = (p[8] | p[9] << 8) / 100
                s[S_MV] = p[10] | p[11] << 8
                s[S_BATT] = p[12]
            elif uuid == 0xFCD2 and len(p) >= 1:
                # BTHome v2: a device byte (bit 0: encrypted), then objects
                if p[0] & 1:
                    s[S_KIND] = 'BTHome, encrypted'
                    continue
                s[S_KIND] = 'BTHome'
                j = 1
                while j + 1 < len(p):
                    obj = p[j]
                    # 1-byte objects: packet id, battery %, count,
                    # humidity %, button event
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
                if fc & 0x08:
                    s[S_KIND] = 'Xiaomi, encrypted'
                    continue
                if not fc & 0x40:
                    if not s[S_KIND]:
                        s[S_KIND] = 'Xiaomi, encrypted'   # (stock firmware: no values sent plain)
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
                s[S_KIND] = 'Xiaomi'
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
            s[S_KIND] = 'Govee'
            s[S_TEMP] = -(v // 1000) / 10 if negative else (v // 1000) / 10
            s[S_HUM] = (v % 1000) / 10
            s[S_BATT] = d[6]


def rebuild():
    # Decodes what came, forgets the silent sensors, and lists them: those
    # with readings first (by name), then the others (with show_all)
    global shown, page
    now = time.ticks_ms()
    for addr in list(sensors):
        if time.ticks_diff(now, sensors[addr][S_SEEN]) > FORGET_MS:
            del sensors[addr]
    for addr in sensors:
        s = sensors[addr]
        if s[S_RAW] is not None:
            decode(s, s[S_RAW])
            s[S_RAW] = None
        if s[S_RESP] is not None:
            decode(s, s[S_RESP])
            s[S_RESP] = None
    # A relay's frames (a nice!nano running ble_relay.py: its address isn't
    # the MAC in them) go to the sensor's entry, unless the sensor itself
    # was heard in the last two scans
    for addr in list(sensors):
        s = sensors[addr]
        src = s[S_MAC]
        if src is None or src == addr:
            continue
        t = sensors.get(src)
        if t is None:
            t = ['', '', None, None, None, None, 0, 0, None, None, src]
            sensors[src] = t
        if t[S_KIND] == 'relay' or time.ticks_diff(s[S_SEEN], t[S_SEEN]) > 2 * SCAN_MS:
            if s[S_NAME]:
                t[S_NAME] = s[S_NAME]
            t[S_KIND] = 'relay'
            for k in (S_TEMP, S_HUM, S_BATT, S_MV, S_RSSI, S_SEEN):
                t[k] = s[k]
        del sensors[addr]
    shown = []
    others = []
    gone = []
    for addr in sensors:
        s = sensors[addr]
        if s[S_TEMP] is not None:
            shown.append(addr)
        elif s[S_KIND] and show_all:
            others.append(addr)
        elif not s[S_KIND]:
            gone.append(addr)
    # Not a sensor (a phone, headphones...): forgotten, so the table keeps
    # room for the sensors (each scan brings them back for a look)
    for addr in gone:
        del sensors[addr]
    shown.sort(key=lambda a: sensors[a][S_NAME] + a.hex())
    others.sort(key=lambda a: sensors[a][S_NAME] + a.hex())
    shown += others
    pages = max(1, (len(shown) + ROWS - 1) // ROWS)
    page = min(page, pages - 1)


def title():
    display.fill_rect(0, 0, WIDTH, TOP - 2, display.BLACK)
    display.font(2)
    display.text(4, 3, 'Thermometers', display.CYAN)
    display.font(1)
    pages = max(1, (len(shown) + ROWS - 1) // ROWS)
    text = '%d/%d  scan %d' % (page + 1, pages, scans)
    display.text(WIDTH - 4 - display.text_width(text), 6, text, DIM)


def draw():
    title()
    display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
    if not shown:
        display.font(2)
        display.text(10, TOP + 25, 'No sensors yet', display.GRAY)
        display.font(1)
        display.text(10, TOP + 50, 'listening for ATC, pvvx, BTHome,', display.GRAY)
        display.text(10, TOP + 62, 'Xiaomi and Govee advertisements', display.GRAY)
        return
    for row in range(ROWS):
        k = page * ROWS + row
        if k >= len(shown):
            break
        addr = shown[k]
        s = sensors[addr]
        y = TOP + row * ROW_H
        display.fill_rect(1, y + 1, WIDTH - 2, ROW_H - 2, ROW_BG)
        name = s[S_NAME] if s[S_NAME] else addr.hex()[6:]
        display.font(1)
        display.text(6, y + 4, name, display.WHITE, ROW_BG)
        if s[S_TEMP] is None:
            # No temperature: what else it sends (a BTHome beacon's battery)
            info = s[S_KIND]
            if s[S_MV] is not None:
                info += '  %.2f V' % (s[S_MV] / 1000)
            if s[S_BATT] is not None:
                info += '  %d%%' % s[S_BATT]
            display.text(6, y + 18, info, display.ORANGE, ROW_BG)
            display.text(WIDTH - 60, y + 18, '%d dBm' % s[S_RSSI], DIM, ROW_BG)
            continue
        t = s[S_TEMP] * 9 / 5 + 32 if fahrenheit else s[S_TEMP]
        color = display.CYAN if s[S_TEMP] < 18 else (display.ORANGE if s[S_TEMP] > 26 else display.GREEN)
        display.font(3)
        text = '%.1f' % t
        display.text(6, y + 15, text, color, ROW_BG)
        w = display.text_width(text)
        display.font(1)
        display.text(10 + w, y + 16, 'F' if fahrenheit else 'C', color, ROW_BG)
        if s[S_HUM] is not None:
            display.font(2)
            display.text(112, y + 17, '%d%%' % (s[S_HUM] + 0.5), display.WHITE, ROW_BG)
        display.font(1)
        batt = ''
        if s[S_BATT] is not None:
            batt = '%d%%' % s[S_BATT]
        if s[S_MV] is not None:
            batt += ' %.2fV' % (s[S_MV] / 1000)
        display.text(WIDTH - 6 - display.text_width(batt), y + 4, batt, DIM, ROW_BG)
        info = '%s %d dBm' % (s[S_KIND], s[S_RSSI])
        display.text(WIDTH - 6 - display.text_width(info), y + 22, info, DIM, ROW_BG)


def start_scan():
    # 5 s, listening all the time, asking for scan responses (the names)
    global scan_done, scans
    scan_done = False
    scans += 1
    ble.gap_scan(SCAN_MS, 30000, 30000, True)


print('ble thermometers: LEFT = next page, RIGHT = C/F (hold: show/hide sensors without values)')
display.fill(display.BLACK)
ble = bluetooth.BLE()
ble.active(True)
ble.irq(irq)
draw()
start_scan()

# --- main loop (tests replace everything below this line) ---
while True:
    event = buttons.get()
    if event != buttons.NONE or scan_done:
        # (no callback on top of the drawing: they wait until enable_irq)
        state = machine.disable_irq()
        pages = max(1, (len(shown) + ROWS - 1) // ROWS)
        if event == buttons.LEFT:
            page = (page + 1) % pages
        elif event == buttons.LEFT_LONG:
            page = (page - 1) % pages
        elif event == buttons.RIGHT:
            fahrenheit = not fahrenheit
        elif event == buttons.RIGHT_LONG:
            show_all = not show_all
            rebuild()
        if scan_done:
            rebuild()
            start_scan()
        draw()
        machine.enable_irq(state)
    time.sleep_ms(30)
