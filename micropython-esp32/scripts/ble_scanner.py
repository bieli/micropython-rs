# Bluetooth LE scanner for the LilyGO TTGO T-Display (FEATURES=tft,ble): the
# devices advertising around, strongest first, with their name, signal,
# maker and address. Scans for 5 s at the start; after that the screen
# changes only when you press a button (like the Wi-Fi scanner): hold RIGHT
# for a new scan.
#
#   LEFT  button (GPIO0):  next device           (hold: previous device)
#   RIGHT button (GPIO35): show / close details  (hold: scan again)
#
# Uses MicroPython's `bluetooth` module (BLE().gap_scan() and its irq
# events) and the native `display` and `buttons` modules.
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
