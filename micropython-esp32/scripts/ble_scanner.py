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
# An MbientLab MetaWear also shows its battery voltage, temperatures and
# the accelerometer live (MetaWear's own protocol, on its 326a9000
# service). Any button disconnects.
#
# Uses MicroPython's `bluetooth` module (BLE().gap_scan(), gap_connect(),
# gattc_*() and their irq events) and the native `display` and `buttons`
# modules.
#
# Written for the BLE firmware's limits: the Bluetooth controller takes
# 64 KB of RAM, which leaves room for about 3 nested Python calls and some
# 250 heap objects. So the irq handler only stores what came (no calls of
# its own); the list is worked out after each scan; the screen is drawn
# with the callbacks held back (machine.disable_irq), so none runs on top
# of the drawing; and a device is 4 objects (its address, its entry, its
# label and name), 20 devices at most.
# No print() while the UI is up: on the TTGO, printed text is drawn on the
# screen too.
# Make it start at every boot:  tools/mpy.py save scripts/ble_scanner.py
import display
import buttons
import machine
import time
from display import WIDTH, HEIGHT, rgb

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
ROW_BG = rgb(30, 40, 75)
SEL_BG = rgb(0, 90, 160)
DIM = display.GRAY
OFF = rgb(70, 70, 90)

# Bluetooth SIG company identifiers (manufacturer data), the common ones
MAKERS = {
    0x004C: 'Apple', 0x0006: 'Microsoft', 0x0075: 'Samsung', 0x00E0: 'Google',
    0x0059: 'Nordic', 0x02E5: 'Espressif', 0x0087: 'Garmin', 0x038F: 'Xiaomi',
    0x0157: 'Huami', 0x0499: 'Ruuvi', 0x0171: 'Amazon', 0x0822: 'Tile',
}
# Advertising types: connectable or not, a scan response
ADV = ('connectable', 'directed', 'scannable', 'beacon', 'response')

# Per device address: [rssi, address type, advertising type, last heard
# (ticks_ms), advertisement and scan response not read yet (or None),
# name, maker, row label]
E_RSSI = 0
E_ATYPE = 1
E_ADV = 2
E_SEEN = 3
E_RAW = 4
E_RESP = 5
E_NAME = 6
E_MAKER = 7
E_LABEL = 8
heard = {}
scan_done = False
scanning = False
gev = []        # connected: the GATT events, as they came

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
        e[E_SEEN] = time.ticks_ms()
        if data[2] == 4:
            e[E_RESP] = data[4]
        else:
            e[E_ATYPE] = data[0]
            e[E_ADV] = data[2]
            e[E_RAW] = data[4]
    elif event == 6:
        scan_done = True
    elif event >= 7:
        gev.append((event, data))


def read_adv(e, adv):
    # The name (types 8, 9) and maker (manufacturer data 0xFF: its company)
    # in advertising data, into the device's entry
    i = 0
    while i + 1 < len(adv):
        n = adv[i]
        if n == 0 or i + 1 + n > len(adv):
            return
        kind = adv[i + 1]
        if kind == 0x09 or (kind == 0x08 and not e[E_NAME]):
            # (characters the font has; a loop, not a comprehension: that
            # would be a call level more)
            name = ''
            for b in adv[i + 2:i + 1 + n]:
                name += chr(b) if 32 <= b <= 126 else '?'
            e[E_NAME] = name
        elif kind == 0xFF and n >= 3 and not e[E_MAKER]:
            company = adv[i + 2] | adv[i + 3] << 8
            e[E_MAKER] = MAKERS.get(company, 'id %04x' % company)
        elif kind in (2, 3) and n >= 3 and not e[E_MAKER]:
            uuid = adv[i + 2] | adv[i + 3] << 8
            if uuid in (0xFE9F, 0xFEF3, 0xFE2C):
                e[E_MAKER] = 'Google'
            elif uuid == 0xFD6F:
                e[E_MAKER] = 'exposure'
        i += 1 + n


def rebuild():
    # The list from what the scan heard, strongest first
    global devices, sel, first
    devices = []
    display.font(2)
    for addr in heard:
        e = heard[addr]
        if e[E_RAW] is not None or e[E_RESP] is not None:
            if e[E_RAW] is not None:
                read_adv(e, e[E_RAW])
            if e[E_RESP] is not None:
                read_adv(e, e[E_RESP])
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


def bars(rssi):
    if rssi >= -60: return 4
    if rssi >= -70: return 3
    if rssi >= -80: return 2
    if rssi >= -90: return 1
    return 0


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
    n = bars(rssi)
    for b in range(4):
        h = (b + 1) * 14 // 4
        display.fill_rect(6 + b * 6, y + 20 - h, 4, h, COLORS[n] if b < n else OFF)
    display.font(2)
    display.text(34, y + 3, e[E_LABEL], display.WHITE, bg)
    display.font(1)
    text = '%d dBm' % rssi
    display.text(WIDTH - 6 - display.text_width(text), y + 3, text, display.WHITE, bg)
    info = e[E_MAKER] if e[E_MAKER] else ADV[e[E_ADV]]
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
    n = bars(rssi)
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
    display.text(8, TOP + 88, 'adv   ' + ADV[e[E_ADV]], display.WHITE, ROW_BG)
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


def move(step):
    global sel, first
    if len(devices) == 0:
        return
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
GATT_MS = 4000
# Service names (16-bit UUIDs)
SERVICES = {
    0x1800: 'GAP', 0x1801: 'GATT', 0x180A: 'Info', 0x180F: 'Battery',
    0x180D: 'Heart', 0x1809: 'Thermo', 0x181A: 'Environ', 0x1812: 'HID',
    0x1816: 'Cycling', 0x1818: 'Power', 0x1819: 'Location', 0x181C: 'User',
    0x1805: 'Time', 0x180E: 'Phone', 0xFE59: 'DFU', 0xFE95: 'Xiaomi',
}
# What is read, and from which services (Generic Access, Device
# Information, Battery, Environmental Sensing)
READ = {
    0x2A00: 'name', 0x2A29: 'maker', 0x2A24: 'model', 0x2A25: 'serial',
    0x2A27: 'hw', 0x2A26: 'fw', 0x2A28: 'sw', 0x2A19: 'battery',
    0x2A6E: 'temp', 0x2A6F: 'humidity',
}
READ_FROM = (0x1800, 0x180A, 0x180F, 0x181A)
# MbientLab MetaWear: its service, command and notification characteristics
MW_SERVICE = bluetooth.UUID('326a9000-85cb-9195-d9dd-464cfbbae75a')._b
MW_CMD = bluetooth.UUID('326a9001-85cb-9195-d9dd-464cfbbae75a')._b
MW_NOTE = bluetooth.UUID('326a9006-85cb-9195-d9dd-464cfbbae75a')._b
# Accelerometer: 12.5 Hz, +-2 g; data notifications on, its interrupt on,
# running (and the reverse)
MW_ACC_ON = (b'\x03\x03\x25\x03', b'\x03\x04\x01', b'\x03\x02\x01\x00', b'\x03\x01\x01')
MW_ACC_OFF = (b'\x03\x01\x00', b'\x03\x02\x00\x01', b'\x03\x04\x00')
# Temperature sources worth showing: the nRF chip and the board's thermistor
MW_TEMPS = {0: 'chip', 3: 'board'}
AXES = ('x', 'y', 'z')
AXIS_COLORS = (display.RED, display.GREEN, display.CYAN)
LINE_H = 12


def wait(code, ms):
    # The first GATT event `code` (or a disconnection) since gev was
    # emptied; None after ms
    t = time.ticks_ms()
    while time.ticks_diff(time.ticks_ms(), t) < ms:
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
    y = TOP + 3 + i * LINE_H
    display.fill_rect(0, y, WIDTH, LINE_H, display.BLACK)
    display.font(1)
    display.text(6, y + 1, text, color)


def draw_acc(acc):
    # The 3 axes: a bar from the middle (40 px per g) and the value
    display.font(1)
    for i in range(3):
        y = TOP + 52 + i * 15
        v = acc[i]
        w = max(-80, min(80, int(v * 40)))
        x0 = 100 + min(0, w)
        x1 = 100 + max(0, w)
        display.fill_rect(16, y, x0 - 16, 11, ROW_BG)
        display.fill_rect(x0, y, x1 - x0, 11, AXIS_COLORS[i])
        display.fill_rect(x1, y, 184 - x1, 11, ROW_BG)
        display.fill_rect(100, y - 1, 1, 13, display.WHITE)
        display.text(6, y + 2, AXES[i], AXIS_COLORS[i])
        text = '%.2f g' % v
        if v >= 0:
            text = '+' + text
        display.fill_rect(188, y, WIDTH - 188, 11, display.BLACK)
        display.text(WIDTH - 4 - display.text_width(text), y + 2, text, display.WHITE)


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
    found = {}
    names = []
    cmd = 0
    note = 0
    try:
        line(1, 'reading services...', display.GRAY)
        del gev[:]
        ble.gattc_discover_services(conn)
        wait(10, GATT_MS)
        services = []
        for g in gev:
            if g[0] == 9:
                services.append((g[1][1], g[1][2], g[1][3]._b))
        chars = []
        for sv in services:
            b = sv[2]
            u = b[0] | b[1] << 8 if len(b) == 2 else -1
            if b == MW_SERVICE:
                names.append('MetaWear')
            elif u == 0x1800 or u == 0x1801:
                pass    # (every device has them)
            elif u in SERVICES:
                names.append(SERVICES[u])
            elif u >= 0:
                names.append('%04x' % u)
            else:
                names.append('custom')
            if u in READ_FROM or b == MW_SERVICE:
                del gev[:]
                ble.gattc_discover_characteristics(conn, sv[0], sv[1])
                wait(12, GATT_MS)
                for g in gev:
                    if g[0] == 11:
                        chars.append((g[1][2], g[1][3], g[1][4]._b))
        line(1, 'reading values...', display.GRAY)
        for ch in chars:
            b = ch[2]
            if b == MW_CMD:
                cmd = ch[0]
            elif b == MW_NOTE:
                note = ch[0]
            if len(b) != 2 or not ch[1] & 0x02:
                continue
            u = b[0] | b[1] << 8
            if u not in READ:
                continue
            del gev[:]
            ble.gattc_read(conn, ch[0])
            if wait(16, GATT_MS) is None:
                continue
            for g in gev:
                if g[0] == 15:
                    d = g[1][2]
                    if u == 0x2A19 and len(d) >= 1:
                        found['battery'] = 'battery %d %%' % d[0]
                    elif u == 0x2A6E and len(d) >= 2:
                        v = d[0] | d[1] << 8
                        if v > 32767:
                            v -= 65536
                        found['temp'] = '%.1f C' % (v / 100)
                    elif u == 0x2A6F and len(d) >= 2:
                        found['humidity'] = '%.0f %%' % ((d[0] | d[1] << 8) / 100)
                    else:
                        text = ''
                        for c in d:
                            text += chr(c) if 32 <= c <= 126 else ''
                        found[READ[u]] = text
    except OSError:
        found['error'] = 'the device stopped answering'
    mw = cmd > 0 and note > 0
    # The text: name in the title, then maker and model, versions, battery,
    # temperature / humidity, services
    name = found.get('name', '') or e[E_NAME] or addr.hex()
    title(fit(name, 110) + '  any key: back', display.GREEN)
    model = found.get('model', '')
    if mw and model == '5':
        model = 'MetaMotion R'
    rows = []
    rows.append(fit((found.get('maker', '') + '  ' + model).strip(), WIDTH - 12))
    text = ''
    for k in ('fw', 'hw', 'sw', 'serial'):
        if found.get(k):
            text += k.replace('serial', 'sn') + ' ' + found[k] + '  '
    rows.append(fit(text.strip(), WIDTH - 12))
    rows.append(found.get('battery', ''))
    text = ''
    if found.get('temp'):
        text = 'temperature ' + found['temp'] + '  '
    if found.get('humidity'):
        text += 'humidity ' + found['humidity']
    rows.append(text.strip())
    if found.get('error'):
        rows.append(found['error'])
    display.fill_rect(0, TOP, WIDTH, HEIGHT - TOP, display.BLACK)
    i = 0
    for text in rows:
        if text or mw:
            line(i, text, display.WHITE)
            i += 1
    if mw:
        i = 8
    # the services, as many rows as are left
    text = 'services:'
    for n in names:
        if display.text_width(text + ' ' + n) > WIDTH - 12 and i < 8:
            line(i, text, display.GRAY)
            i += 1
            text = ' '
        text += ' ' + n
    if i <= 8:
        line(i, fit(text, WIDTH - 12), display.GRAY)
    # Live: a MetaWear's sensors (answers to its commands come as
    # notifications); any device: until a button or the device goes away
    acc = [0.0, 0.0, 0.0]
    sources = b''
    temps = {}
    try:
        if mw:
            del gev[:]
            ble.gattc_write(conn, note + 1, b'\x01\x00', 1)
            wait(17, GATT_MS)
            ble.gattc_write(conn, cmd, b'\x04\x80')
            for q in MW_ACC_ON:
                ble.gattc_write(conn, cmd, q)
            draw_acc(acc)
        poll = time.ticks_ms()
        gone = False
        while not gone and buttons.get() == buttons.NONE:
            if mw and time.ticks_diff(time.ticks_ms(), poll) >= 0:
                poll = time.ticks_add(time.ticks_ms(), 5000)
                for k in range(len(sources)):
                    if sources[k] in MW_TEMPS:
                        ble.gattc_write(conn, cmd, bytes([4, 0x81, k]))
                ble.gattc_write(conn, cmd, b'\x11\x8c')
            state = machine.disable_irq()
            moved = False
            for g in gev:
                if g[0] == 8:
                    gone = True
                elif g[0] == 18:
                    d = g[1][2]
                    if d[0] == 3 and d[1] == 4 and len(d) >= 8:
                        for k in range(3):
                            v = d[2 + 2 * k] | d[3 + 2 * k] << 8
                            if v > 32767:
                                v -= 65536
                            acc[k] = v / 16384
                        moved = True
                    elif d[0] == 4 and d[1] == 0x80:
                        sources = d[4:]
                        poll = time.ticks_ms()
                    elif d[0] == 4 and d[1] == 0x81 and len(d) >= 5 and d[2] < len(sources):
                        v = d[3] | d[4] << 8
                        if v > 32767:
                            v -= 65536
                        temps[MW_TEMPS.get(sources[d[2]], '?')] = v / 8
                        text = 'temperature'
                        for k in ('chip', 'board'):
                            if k in temps:
                                text += '  %s %.1f C' % (k, temps[k])
                        line(3, text, display.WHITE)
                    elif d[0] == 0x11 and d[1] == 0x8C and len(d) >= 5:
                        line(2, 'battery %d %%  %.2f V' % (d[2], (d[3] | d[4] << 8) / 1000), display.WHITE)
            del gev[:]
            if moved:
                draw_acc(acc)
            machine.enable_irq(state)
            time.sleep_ms(30)
        if mw and not gone:
            for q in MW_ACC_OFF:
                ble.gattc_write(conn, cmd, q)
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
        if event == buttons.LEFT:
            move(1)
        elif event == buttons.LEFT_LONG:
            move(-1)
        elif event == buttons.RIGHT and len(devices) > 0:
            details = not details
            redraw()
        elif event == buttons.RIGHT_LONG and details and heard[devices[sel]][E_ADV] <= 1:
            # (callbacks on: the connection's events come through them)
            machine.enable_irq(state)
            connect_view()
            state = machine.disable_irq()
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
