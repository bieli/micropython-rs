# BLE beacon for the LilyGO TTGO T-Display (FEATURES=tft,ble): the board
# advertises itself as a BTHome v2 sensor (https://bthome.io), with its
# battery voltage and how many times LEFT was pressed, so Home Assistant,
# phone apps (nRF Connect, BTHome) and the BLE thermometers app on another
# TTGO (scripts/ble_thermometers.py) can read it without pairing.
#
#   LEFT  button (GPIO0):  a press: counted, and sent as a button event
#   RIGHT button (GPIO35): advertising on / off
#
# The advertisement (31 bytes at most): flags, then BTHome's service data
# (UUID 0xFCD2): a device byte (0x40: version 2, not encrypted), then
# objects by id: 0x00 packet id, 0x01 battery %, 0x09 count, 0x0C voltage
# (mV), 0x3A button event (1: press). The name ("TTGO" and the end of the
# MAC address) goes in the scan response. A new packet id with each change,
# so receivers know it's new; the voltage is measured every 5 s.
# Make it start at every boot:  tools/mpy.py save scripts/ble_beacon.py
import display
import buttons
import time
from display import WIDTH, HEIGHT, rgb

try:
    import bluetooth
except ImportError:
    print('ble beacon: this firmware has no Bluetooth; flash it with: make flash FEATURES=tft,ble')
    display.fill(display.BLACK)
    display.font(2)
    display.text(8, 30, 'No Bluetooth in this', display.RED)
    display.text(8, 50, 'firmware. Flash it with', display.RED)
    display.font(1)
    display.text(8, 85, 'make flash FEATURES=tft,ble', display.YELLOW)
    while True:
        buttons.wait()

INTERVAL_US = 500000       # an advertisement every 0.5 s
MEASURE_MS = 5000
BG = rgb(20, 30, 55)

ble = bluetooth.BLE()
ble.active(True)
mac = ble.config('mac')[1]
name = 'TTGO %02x%02x' % (mac[4], mac[5])

packet = 0
presses = 0
mv = 0
on = True


def battery_percent(mv):
    # A Li-ion cell: 3.3 V empty, 4.2 V full (on USB the reading is higher)
    return max(0, min(100, (mv - 3300) // 9))


def advertise(pressed):
    # The advertisement as it is now (a new packet id), and on air
    global packet
    packet = (packet + 1) % 256
    objects = bytes([0x40, 0x00, packet, 0x01, battery_percent(mv), 0x09, presses % 256,
                     0x0C, mv & 0xFF, mv >> 8])
    if pressed:
        objects += bytes([0x3A, 0x01])
    service = bytes([len(objects) + 3, 0x16, 0xD2, 0xFC]) + objects
    adv = b'\x02\x01\x06' + service
    resp = bytes([len(name) + 1, 0x09]) + name.encode()
    ble.gap_advertise(INTERVAL_US, adv, resp)
    return adv


def draw(adv):
    display.fill(display.BLACK)
    display.font(2)
    display.text(4, 4, 'BLE beacon', display.CYAN)
    display.font(1)
    state = 'on air' if on else 'off'
    display.text(WIDTH - 4 - display.text_width(state), 8, state,
                 display.GREEN if on else display.RED)
    display.fill_rect(1, 24, WIDTH - 2, HEIGHT - 25, BG)
    display.font(2)
    display.text(8, 30, name, display.WHITE, BG)
    display.font(3)
    display.text(8, 52, '%.2f V' % (mv / 1000), display.YELLOW, BG)
    display.font(2)
    display.text(150, 56, '%d%%' % battery_percent(mv), display.WHITE, BG)
    display.font(1)
    display.text(8, 82, 'presses %d   packet %d' % (presses, packet), display.WHITE, BG)
    display.text(8, 96, ':'.join(['%02x' % b for b in mac]) + '  BTHome v2', display.GRAY, BG)
    display.text(8, 110, '%d bytes: %s' % (len(adv), adv.hex()[:30]), display.GRAY, BG)
    display.text(8, 122, 'L: press  R: on/off', display.GRAY, BG)


print('ble beacon: %s, LEFT = press, RIGHT = advertising on/off' % name)
mv = battery_mv()
adv = advertise(False)
draw(adv)
last = time.ticks_ms()

# --- main loop (tests replace everything below this line) ---
while True:
    event = buttons.wait(200)
    changed = False
    pressed = False
    if event == buttons.LEFT:
        presses += 1
        pressed = True
        changed = True
    elif event == buttons.RIGHT:
        on = not on
        changed = True
        if not on:
            ble.gap_advertise(None)
    if time.ticks_diff(time.ticks_ms(), last) >= MEASURE_MS:
        last = time.ticks_ms()
        new = battery_mv()
        if abs(new - mv) >= 20:
            mv = new
            changed = True
    if changed:
        if on:
            adv = advertise(pressed)
        draw(adv)
