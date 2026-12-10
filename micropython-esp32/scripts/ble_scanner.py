# Bluetooth LE scanner for the LilyGO TTGO T-Display (FEATURES=tft,ble): the
# devices advertising around, strongest first, with their name, signal,
# maker and address. Scans for 5 s at the start; after that the screen
# changes only when you press a button (like the Wi-Fi scanner): hold RIGHT
# for a new scan.
#
#   LEFT  button (GPIO0):  next device           (hold: previous device)
#   RIGHT button (GPIO35): show / close details  (hold: scan again;
#                          in the details: connect)
#
# Connected, it shows what the device tells about itself over GATT: its
# name, maker, model, serial and firmware (Device Information), battery
# level, temperature and humidity (Environmental Sensing) and its services.
# An MbientLab MetaWear shows its sensors live (MetaWear's own protocol, on
# its 326a9000 service): battery voltage, temperatures, pressure, light,
# and the accelerometer, gyroscope and magnetometer, as numbers on the
# overview and as bars on a page each (LEFT: next page, RIGHT: back). Other
# devices: any button disconnects.
#
# Uses MicroPython's `bluetooth` module (BLE().gap_scan(), gap_connect(),
# gattc_*() and their irq events) and the native `display` and `buttons`
# modules.
#
# Written for the BLE firmware's limits (measured on the TTGO):
# - Heap objects: 512, and `machine` and `bluetooth` keep 246 of them. The
#   app keeps ~60 (names are one string each, split when needed: each
#   string in a tuple or dict is an object), a device up to ~7 while
#   scanning (20 devices at most), a connection ~40. With ~60 more, the
#   callbacks ran out (MemoryError, events lost).
# - Variables: 128 slots for the globals (66) and the locals of the calls
#   running: connected to a MetaWear, connect_view's and mw_live's (~116).
#   So the GATT reading has a function of its own (its locals go away),
#   and the drawing is inline.
# - Functions: room for 20 next to `machine` and `bluetooth`; 14 here.
# - Stack: about 7 nested Python calls. So the irq handler only stores
#   what came (no calls of its own); the list is worked out after each
#   scan; the screen is drawn with the callbacks held back
#   (machine.disable_irq), so none runs on top of the drawing; and while
#   connected there are no callbacks at all: the app reads the events
#   itself (ble_event()). A callback on top of the connection's calls
#   (main loop, connect_view, read_gatt, wait, machine._event, irq) ran out
#   of stack: RecursionError.
# No print() while the UI is up: on the TTGO, printed text is drawn on the
# screen too.
# Make it start at every boot:  tools/mpy.py save scripts/ble_scanner.py
import display
import buttons
import machine
import time
from display import WIDTH, HEIGHT

try:
    import bluetooth
except ImportError:
    print('ble scanner: this firmware has no Bluetooth; flash it with: make flash FEATURES=tft,ble')
    display.fill(display.BLACK)
    display.font(2)
    display.text(8, 30, 'No Bluetooth in this', display.RED)
    display.text(8, 50, 'firmware. Flash it with', display.RED)
    display.font(1)
    display.text(8, 85, 'make flash FEATURES=tft,ble', display.YELLOW)
    while True:
        buttons.wait()

SCAN_MS = 5000
MAX_DEVICES = 20

# Layout (240 x 135): a title line on top, 4 device rows below
TOP = 24
ROW_H = 27
ROWS = 4
ROW_BG = display.rgb(30, 40, 75)
SEL_BG = display.rgb(0, 90, 160)
DIM = display.GRAY
OFF = display.rgb(70, 70, 90)

# Names go in one string each, split when needed: a string kept in a
# tuple or dict is a heap object of its own, and the heap's object table
# (512, about 190 left once `machine` and `bluetooth` are loaded) is what
# runs out first.
# Bluetooth SIG company identifiers (manufacturer data), the common ones
MAKER_IDS = (0x004C, 0x0006, 0x0075, 0x00E0, 0x0059, 0x02E5, 0x0087, 0x038F,
             0x0157, 0x0499, 0x0171, 0x0822)
MAKER_NAMES = 'Apple Microsoft Samsung Google Nordic Espressif Garmin Xiaomi Huami Ruuvi Amazon Tile'
# Advertising types: connectable or not, a scan response
ADV = 'connectable directed scannable beacon response'

# Per device address: [rssi, address type, advertising type, last heard
# (ticks_ms), advertisement and scan response not read yet (or None),
# name, maker, row label]
E_RSSI = 0
E_ATYPE = 1
E_ADV = 2
E_RAW = 4
E_RESP = 5
E_NAME = 6
E_MAKER = 7
E_LABEL = 8
heard = {}
scan_done = False
scanning = False
gev = []        # connected: the GATT events, as they came (read with
                # ble_event(): no callbacks while connected)

devices = []    # the addresses on screen, strongest first
sel = 0
first = 0
details = False


def irq(event, data):
    # Stores what came (no calls: little stack is left for a callback)
    global scan_done
    if event == 5:
        addr = data[1]
        e = heard.get(addr)
        if e is None:
            if len(heard) >= MAX_DEVICES:
                return
            e = [0, 0, 0, 0, None, None, '', '', '']
            heard[addr] = e
        e[E_RSSI] = data[3]
        if data[2] == 4:
            e[E_RESP] = data[4]
        else:
            e[E_ATYPE] = data[0]
            e[E_ADV] = data[2]
            e[E_RAW] = data[4]
    elif event == 6:
        scan_done = True


def rebuild():
    # The list from what the scan heard, strongest first
    global devices, sel, first
    devices = []
    display.font(2)
    for addr in heard:
        e = heard[addr]
        if e[E_RAW] is not None or e[E_RESP] is not None:
            # The name (types 8, 9) and maker (manufacturer data 0xFF: its
            # company) in the advertisement and the scan response
            for adv in (e[E_RAW], e[E_RESP]):
                i = 0
                while adv is not None and i + 1 < len(adv):
                    n = adv[i]
                    if n == 0 or i + 1 + n > len(adv):
                        break
                    kind = adv[i + 1]
                    if kind == 0x09 or (kind == 0x08 and not e[E_NAME]):
                        # (characters the font has; a loop, not a
                        # comprehension: that would be a call level more)
                        name = ''
                        for b in adv[i + 2:i + 1 + n]:
                            name += chr(b) if 32 <= b <= 126 else '?'
                        e[E_NAME] = name
                    elif kind == 0xFF and n >= 3 and not e[E_MAKER]:
                        company = adv[i + 2] | adv[i + 3] << 8
                        if company in MAKER_IDS:
                            e[E_MAKER] = MAKER_NAMES.split()[MAKER_IDS.index(company)]
                        else:
                            e[E_MAKER] = 'id %04x' % company
                    elif kind in (2, 3) and n >= 3 and not e[E_MAKER]:
                        uuid = adv[i + 2] | adv[i + 3] << 8
                        if uuid in (0xFE9F, 0xFEF3, 0xFE2C):
                            e[E_MAKER] = 'Google'
                        elif uuid == 0xFD6F:
                            e[E_MAKER] = 'exposure'
                    i += 1 + n
            e[E_RAW] = None
            e[E_RESP] = None
            label = e[E_NAME]
            if not label:
                label = (e[E_MAKER] + ' ' if e[E_MAKER] else '') + addr.hex()[6:]
            while len(label) > 1 and display.text_width(label) > 132:
                label = label[:-1]
            e[E_LABEL] = label
        devices.append(addr)
    devices.sort(key=lambda a: -heard[a][E_RSSI])
    sel = 0
    first = 0


COLORS = (display.RED, display.ORANGE, display.YELLOW, display.GREEN, display.GREEN)


def title(text, color):
    display.fill_rect(0, 0, WIDTH, TOP - 2, display.BLACK)
    display.font(2)
    display.text(4, 4, 'BLE', display.CYAN)
    display.font(1)
    w = display.text_width(text)
    display.text(WIDTH - 4 - w, 7, text, color)


def draw_row(i):
    y = TOP + (i - first) * ROW_H
    bg = SEL_BG if i == sel else ROW_BG
    display.fill_rect(1, y + 1, WIDTH - 2, ROW_H - 2, bg)
    e = heard[devices[i]]
    rssi = e[E_RSSI]
    n = 4 if rssi >= -60 else (3 if rssi >= -70 else (2 if rssi >= -80 else (1 if rssi >= -90 else 0)))
    for b in range(4):
        h = (b + 1) * 14 // 4
        display.fill_rect(6 + b * 6, y + 20 - h, 4, h, COLORS[n] if b < n else OFF)
    display.font(2)
    display.text(34, y + 3, e[E_LABEL], display.WHITE, bg)
    display.font(1)
    text = '%d dBm' % rssi
    display.text(WIDTH - 6 - display.text_width(text), y + 3, text, display.WHITE, bg)
    info = e[E_MAKER] if e[E_MAKER] else ADV.split()[e[E_ADV]]
    display.text(WIDTH - 6 - display.text_width(info), y + 14, info,
                 display.WHITE if i == sel else DIM, bg)


def draw_list():
    display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
    if len(devices) == 0:
        display.font(2)
        if scanning:
            display.text(10, TOP + 30, 'Scanning...', display.YELLOW)
            display.font(1)
            display.text(10, TOP + 55, 'listening for %d s' % (SCAN_MS // 1000), display.GRAY)
        else:
            display.text(10, TOP + 30, 'No devices found', display.GRAY)
            display.font(1)
            display.text(10, TOP + 55, 'hold RIGHT to scan again', display.GRAY)
        return
    i = first
    while i < len(devices) and i < first + ROWS:
        draw_row(i)
        i += 1
    if len(devices) > ROWS:
        top = TOP + first * (HEIGHT - TOP) // len(devices)
        h = max(6, ROWS * (HEIGHT - TOP) // len(devices))
        display.fill_rect(WIDTH - 2, TOP, 2, HEIGHT - TOP, display.BLACK)
        display.fill_rect(WIDTH - 2, top, 2, h, DIM)


def draw_details():
    addr = devices[sel]
    e = heard[addr]
    rssi = e[E_RSSI]
    n = 4 if rssi >= -60 else (3 if rssi >= -70 else (2 if rssi >= -80 else (1 if rssi >= -90 else 0)))
    display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
    display.fill_rect(1, TOP + 1, WIDTH - 2, HEIGHT - TOP - 2, ROW_BG)
    display.font(2)
    display.text(8, TOP + 6, e[E_NAME] if e[E_NAME] else '(no name)', display.WHITE, ROW_BG)
    display.font(3)
    w = display.number(8, TOP + 28, rssi, COLORS[n], ROW_BG)
    display.font(1)
    display.text(12 + w, TOP + 38, 'dBm', display.WHITE, ROW_BG)
    for b in range(4):
        h = (b + 1) * 24 // 4
        display.fill_rect(WIDTH - 36 + b * 6, TOP + 50 - h, 4, h, COLORS[n] if b < n else OFF)
    mac = ':'.join(['%02x' % b for b in addr])
    display.text(8, TOP + 60, mac + ('  random' if e[E_ATYPE] else '  public'), display.WHITE, ROW_BG)
    display.text(8, TOP + 74, 'maker ' + (e[E_MAKER] if e[E_MAKER] else '-'), display.WHITE, ROW_BG)
    display.text(8, TOP + 88, 'adv   ' + ADV.split()[e[E_ADV]], display.WHITE, ROW_BG)
    if e[E_ADV] <= 1:
        display.text(WIDTH - 8 - display.text_width('hold R: connect'), TOP + 88,
                     'hold R: connect', display.YELLOW, ROW_BG)
    title('%d of %d' % (sel + 1, len(devices)), display.YELLOW)


def redraw():
    if details and devices:
        draw_details()
    elif scanning:
        title('scanning...', display.YELLOW)
        draw_list()
    else:
        title('%d devices' % len(devices), display.GREEN)
        draw_list()


def start_scan():
    # A new list: 5 s, listening all the time (interval = window), asking
    # for scan responses (names often come in those)
    global scan_done, scanning, devices, sel, first, details
    heard.clear()
    devices = []
    sel = 0
    first = 0
    details = False
    scan_done = False
    scanning = True
    ble.gap_scan(SCAN_MS, 30000, 30000, True)


# --- Connected: GATT ---
# Service names (16-bit UUIDs; GAP and GATT, which all have, aren't shown)
SERVICE_IDS = (0x180A, 0x180F, 0x180D, 0x1809, 0x181A, 0x1812, 0x1816, 0x1818,
               0x1819, 0x181C, 0x1805, 0x180E, 0xFE59, 0xFE95)
SERVICE_NAMES = 'Info Battery Heart Thermo Environ HID Cycling Power Location User Time Phone DFU Xiaomi'
# What is read: device name, maker, model, serial, hardware, firmware and
# software versions, battery level, temperature, humidity (from Generic
# Access, Device Information, Battery, Environmental Sensing: the services
# searched). read_gatt's list has them in this order.
READ_IDS = (0x2A00, 0x2A29, 0x2A24, 0x2A25, 0x2A27, 0x2A26, 0x2A28, 0x2A19,
            0x2A6E, 0x2A6F)
# MbientLab MetaWear: its service, command and notification characteristics
MW_SERVICE = bluetooth.UUID('326a9000-85cb-9195-d9dd-464cfbbae75a')._b
MW_CMD = bluetooth.UUID('326a9001-85cb-9195-d9dd-464cfbbae75a')._b
MW_NOTE = bluetooth.UUID('326a9006-85cb-9195-d9dd-464cfbbae75a')._b
# The sensors on, as MetaWear commands, each after its length: each
# sensor's settings, data notifications, interrupt, start. Accelerometer
# (BMI160): 12.5 Hz, +-2 g. Gyroscope (BMI160): 25 Hz, +-500 deg/s.
# Magnetometer (BMM150): 10 Hz, the "regular" preset (9 x/y and 15 z
# repetitions). Barometer (BMP280): standard oversampling, a pressure every
# 1 s. Light (LTR329): gain 1, 100 ms, every 1 s. And off again. (One bytes
# object each, not a tuple of 32: the heap's object table, 512 entries, is
# what runs out first)
MW_ON = (b'\x04\x03\x03\x25\x03\x03\x03\x04\x01\x04\x03\x02\x01\x00\x03\x03\x01\x01'
         + b'\x04\x13\x03\x26\x02\x03\x13\x05\x01\x04\x13\x02\x01\x00\x03\x13\x01\x01'
         + b'\x04\x15\x04\x04\x0e\x03\x15\x03\x00\x03\x15\x05\x01\x04\x15\x02\x01\x00'
         + b'\x03\x15\x01\x01\x04\x12\x03\x2c\xa0\x03\x12\x01\x01\x04\x12\x04\x01\x01'
         + b'\x04\x14\x02\x00\x04\x03\x14\x03\x01\x03\x14\x01\x01')
MW_OFF = (b'\x03\x03\x01\x00\x04\x03\x02\x00\x01\x03\x03\x04\x00\x03\x13\x01\x00\x04\x13\x02\x00\x01\x03\x13\x05\x00'
          + b'\x03\x15\x01\x00\x04\x15\x02\x00\x01\x03\x15\x05\x00\x04\x12\x04\x00\x00\x03\x12\x01\x00\x03\x14\x01\x00'
          + b'\x03\x14\x03\x00')
# The motion sensors: data notification (module, register), LSB per unit,
# bar pixels per unit (80 each side); their overview label, unit and page
# title (3 words each)
MOTION = ((3, 4, 16384, 40), (0x13, 5, 65.6, 0.32), (0x15, 5, 16, 0.8))
MOTION_TEXT = 'acc g accelerometer gyro dps gyroscope mag uT magnetometer'
AXIS_COLORS = (display.RED, display.GREEN, display.CYAN)
# Overview: where the x, y, z values end (right-aligned)
COLS = (112, 162, 212)


def wait(code, ms):
    # The first GATT event `code` (or a disconnection) since gev was
    # emptied; None after ms. Connected, the callbacks are off: the events
    # are read here (ble_event() also lets the controller's driver work), so
    # no callback runs on top of the connection's calls (it ran out of
    # stack: RecursionError)
    t = time.ticks_ms()
    while time.ticks_diff(time.ticks_ms(), t) < ms:
        e = ble_event()
        while e is not None:
            if e[0] >= 7:
                gev.append((e[0], e[1:]))
            e = ble_event()
        for g in gev:
            if g[0] == code or g[0] == 8:
                return g
        time.sleep_ms(20)
    return None


def fit(text, width):
    display.font(1)
    while len(text) > 1 and display.text_width(text) > width:
        text = text[:-1]
    return text


def line(i, text, color):
    # Text row i of the connected view
    y = TOP + 3 + i * 12
    display.fill_rect(0, y, WIDTH, 12, display.BLACK)
    display.font(1)
    display.text(6, y + 1, text, color)


def mw_live(conn, cmd, note, rows, name):
    # A MetaWear's sensors, live: commands go to `cmd`, answers and data
    # come as notifications on `note`. Pages: the overview, then the
    # accelerometer, gyroscope and magnetometer as bars. LEFT: next page
    # (hold: previous), RIGHT: back. True if the device went away.
    del gev[:]
    ble.gattc_write(conn, note + 1, b'\x01\x00', 1)
    wait(17, 4000)
    ble.gattc_write(conn, cmd, b'\x04\x80')
    i = 0
    while i < len(MW_ON):
        ble.gattc_write(conn, cmd, MW_ON[i + 1:i + 1 + MW_ON[i]])
        i += 1 + MW_ON[i]
    motion = [[0.0, 0.0, 0.0], [0.0, 0.0, 0.0], [0.0, 0.0, 0.0]]
    fresh = [True, True, True]
    sources = b''
    temps = [None, None]
    env = ['', '']
    page = 0
    shown = -1
    drawn = time.ticks_ms()
    poll = time.ticks_ms()
    gone = False
    while not gone:
        b = buttons.get()
        if b == buttons.RIGHT or b == buttons.RIGHT_LONG:
            break
        if b == buttons.LEFT:
            page = (page + 1) % 4
        elif b == buttons.LEFT_LONG:
            page = (page + 3) % 4
        if time.ticks_diff(time.ticks_ms(), poll) >= 0:
            # temperatures and battery every 5 s (the rest streams)
            poll = time.ticks_add(time.ticks_ms(), 5000)
            for k in range(len(sources)):
                # (temperature sources worth showing: 0 the nRF chip, 3 the
                # board's thermistor)
                if sources[k] == 0 or sources[k] == 3:
                    ble.gattc_write(conn, cmd, bytes([4, 0x81, k]))
            ble.gattc_write(conn, cmd, b'\x11\x8c')
        # the events that came (the callbacks are off while connected)
        e = ble_event()
        while e is not None:
            if e[0] >= 7:
                gev.append((e[0], e[1:]))
            e = ble_event()
        for g in gev:
            if g[0] == 8:
                gone = True
            elif g[0] == 18:
                d = g[1][2]
                k = -1
                for i in range(3):
                    if d[0] == MOTION[i][0] and d[1] == MOTION[i][1]:
                        k = i
                if k >= 0 and len(d) >= 8:
                    m = motion[k]
                    for i in range(3):
                        v = d[2 + 2 * i] | d[3 + 2 * i] << 8
                        if v > 32767:
                            v -= 65536
                        m[i] = v / MOTION[k][2]
                    fresh[k] = True
                    continue
                if d[0] == 0x12 and d[1] == 1 and len(d) >= 6:
                    env[0] = 'pressure %.1f hPa' % ((d[2] | d[3] << 8 | d[4] << 16 | d[5] << 24) / 25600)
                    i = 4
                elif d[0] == 0x14 and d[1] == 3 and len(d) >= 6:
                    env[1] = 'light %.0f lx' % ((d[2] | d[3] << 8 | d[4] << 16 | d[5] << 24) / 1000)
                    i = 4
                elif d[0] == 4 and d[1] == 0x80:
                    sources = d[4:]
                    poll = time.ticks_ms()
                    i = -1
                elif d[0] == 4 and d[1] == 0x81 and len(d) >= 5 and d[2] < len(sources):
                    v = d[3] | d[4] << 8
                    if v > 32767:
                        v -= 65536
                    temps[0 if sources[d[2]] == 0 else 1] = v / 8
                    i = 3
                elif d[0] == 0x11 and d[1] == 0x8C and len(d) >= 5:
                    rows[2] = 'battery %d %%  %.2f V' % (d[2], (d[3] | d[4] << 8) / 1000)
                    i = 2
                else:
                    i = -1
                if i == 3:
                    text = 'temperature'
                    if temps[0] is not None:
                        text += '  chip %.1f C' % temps[0]
                    if temps[1] is not None:
                        text += '  board %.1f C' % temps[1]
                    rows[3] = text
                elif i == 4:
                    rows[4] = (env[0] + '   ' + env[1]).strip()
                if i >= 0 and page == 0 and shown == 0:
                    line(i, rows[i], display.WHITE)
        del gev[:]
        if page != shown:
            shown = page
            fresh = [True, True, True]
            if page == 0:
                title(fit(name, 90) + '  L: page  R: back', display.GREEN)
                display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
                for i in range(5):
                    line(i, rows[i], display.WHITE)
                for i in range(3):
                    display.text(COLS[i] - display.text_width('xyz'[i]), TOP + 64, 'xyz'[i], AXIS_COLORS[i])
            else:
                m = MOTION_TEXT.split()
                title(m[3 * page - 1] + ', ' + m[3 * page - 2] + '   L: page  R: back', display.CYAN)
                display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
        # (the values redrawn 5 times a second on the overview, 16 as bars)
        now = time.ticks_ms()
        if time.ticks_diff(now, drawn) >= (200 if page == 0 else 60):
            drawn = now
            if page == 0:
                # the overview's rows 6-8: x, y, z of each motion sensor
                for k in range(3):
                    if not fresh[k]:
                        continue
                    fresh[k] = False
                    m = MOTION_TEXT.split()
                    v = motion[k]
                    y = TOP + 3 + (6 + k) * 12
                    display.fill_rect(0, y, WIDTH, 12, display.BLACK)
                    display.font(1)
                    display.text(6, y + 1, m[3 * k], display.WHITE)
                    for i in range(3):
                        text = ('%.2f' if k == 0 else '%.1f') % v[i]
                        if v[i] >= 0:
                            text = '+' + text
                        display.text(COLS[i] - display.text_width(text), y + 1, text, AXIS_COLORS[i])
                    display.text(COLS[2] + 4, y + 1, m[3 * k + 1], display.GRAY)
            elif fresh[page - 1]:
                # a sensor's page: x, y, z as bars from the middle, values
                fresh[page - 1] = False
                m = MOTION[page - 1]
                v = motion[page - 1]
                display.font(2)
                for i in range(3):
                    y = TOP + 8 + i * 36
                    w = max(-80, min(80, int(v[i] * m[3])))
                    x0 = 100 + min(0, w)
                    x1 = 100 + max(0, w)
                    display.fill_rect(16, y, x0 - 16, 24, ROW_BG)
                    display.fill_rect(x0, y, x1 - x0, 24, AXIS_COLORS[i])
                    display.fill_rect(x1, y, 184 - x1, 24, ROW_BG)
                    display.fill_rect(100, y - 2, 1, 28, display.WHITE)
                    display.text(2, y + 4, 'xyz'[i], AXIS_COLORS[i])
                    text = ('%.2f' if page == 1 else '%.1f') % v[i]
                    if v[i] >= 0:
                        text = '+' + text
                    display.fill_rect(186, y, WIDTH - 186, 24, display.BLACK)
                    display.text(WIDTH - 2 - display.text_width(text), y + 4, text, display.WHITE)
        time.sleep_ms(20)
    if not gone:
        i = 0
        while i < len(MW_OFF):
            ble.gattc_write(conn, cmd, MW_OFF[i + 1:i + 1 + MW_OFF[i]])
            i += 1 + MW_OFF[i]
    return gone


def read_gatt(conn):
    # What the device says over GATT: a list of READ_IDS' values as text
    # ('' when not there), then [10] a MetaWear's command handle, [11] its
    # notification handle, [12] the services' names, [13] an error. (Its
    # own function: its locals are gone again before the live view, which
    # needs the variable slots: 128 in all, globals included)
    found = ['', '', '', '', '', '', '', '', '', '', 0, 0, '', '']
    try:
        line(1, 'reading services...', display.GRAY)
        del gev[:]
        ble.gattc_discover_services(conn)
        wait(10, 4000)
        services = []
        for g in gev:
            if g[0] == 9:
                services.append((g[1][1], g[1][2], g[1][3]))
        chars = []
        for sv in services:
            b = sv[2]
            u = b[0] | b[1] << 8 if len(b) == 2 else -1
            if b == MW_SERVICE:
                found[12] += ' MetaWear'
            elif u in SERVICE_IDS:
                found[12] += ' ' + SERVICE_NAMES.split()[SERVICE_IDS.index(u)]
            elif u > 0x1801 or u < 0x1800:
                found[12] += ' custom' if u < 0 else ' %04x' % u
            if u in (0x1800, 0x180A, 0x180F, 0x181A) or b == MW_SERVICE:
                del gev[:]
                ble.gattc_discover_characteristics(conn, sv[0], sv[1])
                wait(12, 4000)
                for g in gev:
                    if g[0] == 11:
                        chars.append((g[1][2], g[1][3], g[1][4]))
        line(1, 'reading values...', display.GRAY)
        for ch in chars:
            b = ch[2]
            if b == MW_CMD:
                found[10] = ch[0]
            elif b == MW_NOTE:
                found[11] = ch[0]
            if len(b) != 2 or not ch[1] & 0x02:
                continue
            u = b[0] | b[1] << 8
            if u not in READ_IDS:
                continue
            k = READ_IDS.index(u)
            del gev[:]
            ble.gattc_read(conn, ch[0])
            if wait(16, 4000) is None:
                continue
            for g in gev:
                if g[0] == 15:
                    d = g[1][2]
                    if k == 7 and len(d) >= 1:
                        found[7] = 'battery %d %%' % d[0]
                    elif k == 8 and len(d) >= 2:
                        v = d[0] | d[1] << 8
                        if v > 32767:
                            v -= 65536
                        found[8] = '%.1f C' % (v / 100)
                    elif k == 9 and len(d) >= 2:
                        found[9] = '%.0f %%' % ((d[0] | d[1] << 8) / 100)
                    elif k < 7:
                        text = ''
                        for c in d:
                            text += chr(c) if 32 <= c <= 126 else ''
                        found[k] = text
    except OSError:
        found[13] = 'the device stopped answering'
    return found


def connect_view():
    # Connect to the selected device, show what it says over GATT, until a
    # button or the device goes away (a MetaWear: live, until then)
    addr = devices[sel]
    e = heard[addr]
    title('connecting...', display.YELLOW)
    display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
    del gev[:]
    ble.gap_connect(e[E_ATYPE], addr, 3000)
    g = wait(7, 4000)
    if g is None or g[0] != 7:
        title('no connection', display.RED)
        line(1, 'The device did not answer', display.GRAY)
        line(3, 'any button: back', display.GRAY)
        buttons.wait()
        return
    conn = g[1][0]
    found = read_gatt(conn)
    cmd = found[10]
    note = found[11]
    mw = cmd > 0 and note > 0
    # The text: maker and model, versions, battery, temperature / humidity
    name = found[0] or e[E_NAME] or addr.hex()
    model = found[2]
    if mw and model == '5':
        model = 'MetaMotion R'
    rows = []
    rows.append(fit((found[1] + '  ' + model).strip(), WIDTH - 12))
    text = ''
    for k in range(4):
        # firmware, hardware, software, serial
        if found[(5, 4, 6, 3)[k]]:
            text += 'fw hw sw sn'.split()[k] + ' ' + found[(5, 4, 6, 3)[k]] + '  '
    rows.append(fit(text.strip(), WIDTH - 12))
    rows.append(found[7])
    text = ''
    if found[8]:
        text = 'temperature ' + found[8] + '  '
    if found[9]:
        text += 'humidity ' + found[9]
    rows.append(text.strip())
    rows.append(found[13])
    try:
        if mw:
            mw_live(conn, cmd, note, rows, name)
        else:
            # The text and the services (as many rows as are left), until a
            # button or the device goes away
            title(fit(name, 110) + '  any key: back', display.GREEN)
            display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
            i = 0
            for text in rows:
                if text:
                    line(i, text, display.WHITE)
                    i += 1
            text = 'services:'
            for n in found[12].split():
                if display.text_width(text + ' ' + n) > WIDTH - 12 and i < 8:
                    line(i, text, display.GRAY)
                    i += 1
                    text = ' '
                text += ' ' + n
            if i <= 8:
                line(i, fit(text, WIDTH - 12), display.GRAY)
            gone = False
            while not gone and buttons.get() == buttons.NONE:
                x = ble_event()
                while x is not None:
                    gone = gone or x[0] == 8
                    x = ble_event()
                time.sleep_ms(50)
    except OSError:
        pass
    title('disconnecting...', display.YELLOW)
    del gev[:]
    try:
        ble.gap_disconnect(conn)
    except OSError:
        pass
    wait(8, 2000)
    del gev[:]


# The banner first: display.fill() then clears it from the screen
print('ble scanner: LEFT = next (hold: previous), RIGHT = details (hold: scan again)')
display.fill(display.BLACK)
ble = bluetooth.BLE()
ble.active(True)
ble.irq(irq)
start_scan()
redraw()

# --- main loop (tests replace everything below this line) ---
while True:
    event = buttons.get()
    if event != buttons.NONE or scan_done:
        # (no callback on top of the drawing: they wait until enable_irq)
        state = machine.disable_irq()
        if (event == buttons.LEFT or event == buttons.LEFT_LONG) and len(devices) > 0:
            # next device (hold: previous); the list scrolls with it
            step = 1 if event == buttons.LEFT else -1
            old = sel
            sel = (sel + step) % len(devices)
            if details:
                draw_details()
            elif sel < first or sel >= first + ROWS:
                first = max(0, min(sel - (ROWS - 1 if step > 0 else 0), len(devices) - ROWS))
                if sel < first:
                    first = sel
                draw_list()
            else:
                draw_row(old)
                draw_row(sel)
        elif event == buttons.RIGHT and len(devices) > 0:
            details = not details
            redraw()
        elif event == buttons.RIGHT_LONG and details and heard[devices[sel]][E_ADV] <= 1:
            # (the callbacks stay off: connected, the app reads the events
            # itself, ble_event())
            connect_view()
            redraw()
        elif event == buttons.RIGHT_LONG and not scanning:
            start_scan()
            redraw()
        if scan_done:
            # (once per scan: then the screen stays as it is until a button)
            scan_done = False
            scanning = False
            rebuild()
            redraw()
        machine.enable_irq(state)
    # (the irq handler runs while this sleeps)
    time.sleep_ms(30)
