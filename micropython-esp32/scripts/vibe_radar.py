# VIBE RADAR: how far away is your friend? An ESP-NOW distance meter for two
# boards, no router, no app, no cloud. Run this same script on both
# (firmware built with FEATURES=tft,espnow on a TTGO T-Display,
# FEATURES=espnow on any other ESP32 board).
#
# Each board gets a name from its MAC address (NEON FOX, COZY AXOLOTL, ...),
# finds the other one with broadcast "hello"s, then pings it 4 times a second
# with acknowledged unicast messages. From the signal strength both ways it
# estimates the distance with the log-distance path loss model:
#
#     distance = 10 ** ((RSSI at 1 m - RSSI) / (10 * n))
#
# where n is how much the environment eats the signal (2 in open air, more
# indoors and through walls). Calibrate it: hold the boards 1 m apart and
# long-press LEFT. Then play hot & cold: hide one board, find it with the
# other ("WARMER" / "COLDER").
#
# TTGO T-Display:
#   LEFT  (GPIO0):  next screen: RADAR -> SCOPE -> STATS   (hold: calibrate at 1 m)
#   RIGHT (GPIO35): BOOP your friend (their screen flashes) (hold: environment)
#   hold both:      LONG RANGE on/off (Espressif's LR mode, 250 kbps instead
#                   of 1 Mbps: further, slower); the friend switches too
# Other boards (no display): the LED blinks faster the closer the friend is,
# BOOT boops (hold: calibrate at 1 m), status lines go to the serial port;
# they follow the friend's LONG RANGE switch.
#
# On a battery: 30 s without a friend heard and without a button pressed,
# the board goes to deep sleep (the screen and radio off, the chip at
# microamps; the last 5 s are counted down, a button press cancels it).
# Only the RESET button (or power) starts the radar again.
#
# What it teaches: RSSI is noisy (smoothing), it's not the same both ways
# (antennas, orientation: see STATS), a MAC-level ACK tells link quality and
# airtime, and the path loss exponent decides everything beyond 1 m.
#
# Make it start at every boot:  tools/mpy.py save scripts/vibe_radar.py
# Smoother on the TTGO at 240 MHz:  make flash FEATURES=tft,espnow CPU_MHZ=240
import time
import math
import buttons

try:
    import display
    HEADLESS = False
except ImportError:
    HEADLESS = True

try:
    import network
    import espnow
except ImportError:
    print('vibe radar: this firmware has no ESP-NOW; flash it with: make flash FEATURES=tft,espnow')
    if not HEADLESS:
        display.fill(display.BLACK)
        display.font(2)
        display.text(8, 30, 'No ESP-NOW in this', display.RED)
        display.text(8, 50, 'firmware. Flash it with', display.RED)
        display.font(1)
        display.text(8, 85, 'make flash FEATURES=tft,espnow', display.YELLOW)
    while True:
        buttons.wait()

CHANNEL = 1                  # both boards must use the same one
PING_MS = 250                # pings while the friend answers
LOST_PING_MS = 1000          # ... and while it doesn't (a lost ping blocks ~100 ms)
HELLO_MS = 1000              # broadcast hello: how the boards find each other
GHOST_MS = 3000              # nothing heard for this long: ghosted
SENSITIVITY = -90            # dBm: about the weakest packet ESP-NOW still gets
HISTORY = 115                # RSSI samples kept for the scope (2 px each)
CFG = 'vibe.cfg'
LR_RATE = 41                 # ESP-NOW rate in long range: 250 kbps (42: 500 kbps)
SLEEP_MS = 30000             # alone and untouched this long: deep sleep
WARN_MS = 5000               # ... counted down on the screen for the last 5 s

# Path loss exponent presets: (name, n)
ENVS = [('OPEN AIR', 2.0), ('INDOOR', 2.7), ('THRU WALLS', 3.5)]

# How close, by distance in meters: the vibe
VIBES = [(0.5, 'BESTIES'), (2.0, 'SAME DESK'), (6.0, 'SAME ROOM'),
         (15.0, 'NEXT ROOM'), (40.0, 'LONG DISTANCE'), (1e9, 'BARELY THERE')]

ADJ = ['NEON', 'CHILL', 'COSMIC', 'SNEAKY', 'TURBO', 'PIXEL', 'LOFI', 'GLITCHY',
       'SPICY', 'COZY', 'HYPER', 'SALTY', 'MELLOW', 'RETRO', 'QUANTUM', 'FERAL']
ANIMAL = ['FOX', 'OTTER', 'AXOLOTL', 'CAPYBARA', 'GECKO', 'PANDA', 'RACCOON', 'CORGI',
          'FROG', 'LYNX', 'SHIBA', 'MOTH', 'KOI', 'YAK', 'NARWHAL', 'CRAB']

# Deep sleep: a firmware from before machine.deepsleep() never sleeps
try:
    deepsleep
except NameError:
    deepsleep = None

# The calibration, environment and long range survive a reset
rssi_1m = -45
env = 1
lr = False
try:
    f = open(CFG)
    parts = f.read().split()
    f.close()
    if -80 <= int(parts[0]) <= -20:
        rssi_1m = int(parts[0])
    env = int(parts[1]) % len(ENVS)
    lr = len(parts) > 2 and parts[2] == '1'
except (OSError, ValueError, IndexError):
    pass

sta = network.WLAN(network.STA_IF)
sta.active(True)
sta.config(channel=CHANNEL)
mac = sta.config('mac')
me = ADJ[mac[4] % 16] + ' ' + ANIMAL[mac[5] % 16]

e = espnow.ESPNow()
e.active(True)
BROADCAST = b'\xff' * 6
e.add_peer(BROADCAST)

# Long range: with MODE_LR next to b/g/n a board hears both LR and normal
# frames, so switching is just the rate it sends at (a firmware from before
# config(protocol=) and config(rate=) has no long range)
try:
    sta.config(protocol=network.MODE_11B | network.MODE_11G | network.MODE_11N | network.MODE_LR)
    LR_OK = True
except Exception:
    LR_OK = False
lr = lr and LR_OK


def set_lr(on):
    global lr
    e.config(rate=LR_RATE if on else 0)
    lr = on


# Every time: a rate another script left behind would make us inaudible
if LR_OK:
    set_lr(lr)
HELLO = b'VRH' + me.encode()
BOOP = b'VRB' + me.encode()

# The friend
peer = None              # MAC address
peer_name = '?'
last_heard = 0           # ticks_ms of its last message
mine = None              # smoothed RSSI we hear it at (dBm, float)
theirs = None            # what it hears us at (from its pings)
theirs_at = 0
rssi = None              # the two combined: what the distance comes from
hist = []                # rssi over time (ints), for the scope and the trend

# Our pings: acknowledged or not (last 20), ACK time (us)
acks = []
ack_us = 0
ack_min = 0
ack_max = 0
tx = 0
rx = 0
seq = 0

# Timers and UI state
now = time.ticks_ms()
next_ping = now
next_hello = now
next_draw = now
next_hist = now
screen = 0               # 0 radar, 1 scope, 2 stats
dirty = True             # redraw everything (screen change)
sweep = 0
toast = ''
toast_until = now
booped_by = ''
boop_until = now
boop_shown = False
cal_until = 0            # calibrating until then (0: not)
cal_sum = 0
cal_n = 0
combo_until = now        # both buttons held: ignore the second long press
led = False
next_blink = now
last_active = now        # a button or a friend's message: awake for SLEEP_MS more

if not HEADLESS:
    BLACK = display.BLACK
    WHITE = display.WHITE
    DIM = display.GRAY
    GRID = display.rgb(0, 70, 40)
    RADAR_GREEN = display.rgb(0, 255, 120)
    BAR_BG = display.rgb(30, 30, 50)
    PINK = display.rgb(255, 60, 170)
    # Vibe colors, close (green) to far (red)
    VIBE_COLORS = [display.rgb(0, 255, 140), display.rgb(120, 255, 0), display.YELLOW,
                   display.ORANGE, display.rgb(255, 80, 0), display.RED]
    # The radar: center, radius; the sweep's 24 directions
    CX = 58
    CY = 76
    R = 46
    SWEEP = []
    for i in range(24):
        a = i * math.pi / 12
        SWEEP.append((int(R * math.cos(a)), int(R * math.sin(a))))
    # The scope: dBm range and area
    SC_TOP = 22
    SC_H = 92
    SC_MIN = -95
    SC_MAX = -25


def save_cfg():
    f = open(CFG, 'w')
    f.write('%d %d %d' % (rssi_1m, env, 1 if lr else 0))
    f.close()


def distance(r):
    return 10 ** ((rssi_1m - r) / (10 * ENVS[env][1]))


def vibe_index(d):
    i = 0
    while d >= VIBES[i][0]:
        i += 1
    return i


def draw_radar():
    # Left: the radar with the friend's blip (log scale: 1, 10, 100 m rings);
    # right: distance, vibe, trend, signal
    display.font(1)
    display.fill_circle(CX, CY, R, BLACK)
    display.circle(CX, CY, R // 3, GRID)
    display.circle(CX, CY, 2 * R // 3, GRID)
    display.circle(CX, CY, R, GRID)
    display.hline(CX - R, CY, 2 * R, GRID)
    display.vline(CX, CY - R, 2 * R, GRID)
    dx, dy = SWEEP[sweep]
    display.line(CX, CY, CX + dx, CY + dy, RADAR_GREEN)
    display.text(CX + R // 3 - 4, CY + 2, '1m', DIM)
    display.text(CX + 2 * R // 3 - 6, CY + 2, '10m', DIM)
    display.fill_rect(124, 20, 116, 104, BLACK)
    if ghosted or rssi is None:
        display.font(2)
        display.text(130, 40, 'GHOSTED' if peer is not None else 'SEARCHING', DIM)
        display.font(1)
        display.text(130, 62, 'no friend heard' if peer is None else 'friend went quiet', DIM)
        display.text(130, 74, 'same script, ch %d?' % CHANNEL, DIM)
        return
    d = distance(rssi)
    vi = vibe_index(d)
    color = VIBE_COLORS[vi]
    # The blip: its radius by log10 of the distance, 0.1 m at the center
    br = int(R * (math.log10(d) + 1) / 3)
    br = max(3, min(R - 3, br))
    display.fill_circle(CX + br * 7 // 10, CY - br * 7 // 10, 5, color)
    display.circle(CX + br * 7 // 10, CY - br * 7 // 10, 8, color)
    display.font(3)
    if d < 10:
        text = '%.1f m' % d
    else:
        text = '%d m' % int(d)
    display.text(130, 24, text, WHITE)
    display.font(2)
    display.text(130, 50, VIBES[vi][1], color)
    display.font(1)
    if trend > 0:
        display.text(130, 70, 'WARMER  ^^', VIBE_COLORS[0])
    elif trend < 0:
        display.text(130, 70, 'COLDER  vv', display.CYAN)
    else:
        display.text(130, 70, 'steady', DIM)
    # Signal bars, like a phone
    bars = 4 if rssi >= -55 else 3 if rssi >= -67 else 2 if rssi >= -75 else 1 if rssi >= -85 else 0
    for i in range(4):
        h = 6 + i * 5
        display.fill_rect(130 + i * 9, 106 - h, 7, h, color if i < bars else BAR_BG)
    display.text(170, 90, '%d dBm' % int(rssi), WHITE)
    display.text(170, 100, '%d%% ack' % ack_pct, DIM)


def draw_scope():
    # RSSI over the last ~30 s, with the 1 m level and the sensitivity limit
    display.font(1)
    display.fill_rect(0, SC_TOP, 240, SC_H, BLACK)
    span = SC_MAX - SC_MIN
    for level in (-30, -50, -70, -90):
        y = SC_TOP + (SC_MAX - level) * SC_H // span
        display.hline(0, y, 240, GRID)
        display.text(2, y - 9, '%d' % level, DIM)
    y = SC_TOP + (SC_MAX - rssi_1m) * SC_H // span
    display.hline(0, y, 240, display.rgb(90, 90, 0))
    display.text(200, y - 9, '1 m', display.YELLOW)
    x = 240 - 2 * len(hist)
    py = -1
    for v in hist:
        v = max(SC_MIN, min(SC_MAX, v))
        y = SC_TOP + (SC_MAX - v) * SC_H // span
        if py >= 0:
            display.line(x - 2, py, x, y, RADAR_GREEN)
        py = y
        x += 2
    display.fill_rect(0, 116, 240, 9, BLACK)
    if len(hist) > 0:
        lo = min(hist)
        hi = max(hist)
        display.text(2, 116, 'now %d  min %d  max %d  jitter %d dB' % (hist[-1], lo, hi, hi - lo), WHITE)


def draw_stats():
    display.fill_rect(0, 20, 240, 105, BLACK)
    display.font(1)
    y = 22
    display.text(2, y, 'ME   ' + me, display.CYAN)
    y += 11
    if peer is None:
        display.text(2, y, 'PEER nobody yet', DIM)
    else:
        display.text(2, y, 'PEER ' + peer_name, PINK)
        y += 11
        display.text(2, y, '     ' + ':'.join('%02x' % b for b in peer), DIM)
    y += 13
    hear = '--' if mine is None else '%d' % int(mine)
    they = '--' if theirs is None else '%d' % theirs
    asym = ''
    if mine is not None and theirs is not None:
        asym = '  asym %d dB' % abs(int(mine) - theirs)
    display.text(2, y, 'RSSI I hear %s / they hear %s%s' % (hear, they, asym), WHITE)
    y += 11
    display.text(2, y, 'ACK  %d%% of %d   %d.%d / %d.%d / %d.%d ms' % (
        ack_pct, len(acks), ack_min // 1000, ack_min // 100 % 10,
        ack_us // 1000, ack_us // 100 % 10, ack_max // 1000, ack_max // 100 % 10), WHITE)
    y += 11
    display.text(2, y, 'PKTS tx %d  rx %d  ch %d  %s' % (tx, rx, CHANNEL, 'LR 250 kbps' if lr else '1 Mbps'), WHITE)
    y += 13
    n = ENVS[env][1]
    display.text(2, y, 'MODEL %d dBm @ 1 m, n=%.1f %s' % (rssi_1m, n, ENVS[env][0]), display.YELLOW)
    y += 11
    reach = 10 ** ((rssi_1m - SENSITIVITY) / (10 * n))
    display.text(2, y, 'RANGE about %d m (at %d dBm)' % (int(reach), SENSITIVITY), display.YELLOW)


def sleep_now():
    # Screen and backlight off, then the chip: a wake-up (RESET) is a boot
    print('%s: %d s without a friend or a button: deep sleep (RESET wakes it)' % (me, SLEEP_MS // 1000))
    if HEADLESS:
        led_off()
    else:
        display.fill(BLACK)
        display.font(3)
        display.text(120 - display.text_width('zzz...') // 2, 35, 'zzz...', display.rgb(120, 80, 200))
        display.font(1)
        display.text(120 - display.text_width('no friend nearby') // 2, 78, 'no friend nearby', DIM)
        display.text(120 - display.text_width('press RST to wake me') // 2, 92, 'press RST to wake me', WHITE)
        time.sleep_ms(1500)
        display.sleep()
    time.sleep_ms(50)            # the message leaves the serial port
    deepsleep()


def draw_frame():
    # Title bar and hints: once per screen change
    display.fill(BLACK)
    display.fill_rect(0, 0, 240, 17, display.rgb(40, 0, 70))
    display.font(2)
    display.text(4, 2, 'VIBE RADAR', PINK)
    display.font(1)
    name = ['radar', 'scope', 'stats'][screen]
    display.text(96, 5, name, WHITE)
    if lr:
        display.text(102 + display.text_width(name), 5, 'LR', display.ORANGE)
    display.text(240 - display.text_width(me) - 4, 5, me, display.CYAN)
    display.text(2, 126, 'L: screen  hold: calibrate', DIM)
    display.text(150, 126, 'R: boop  hold: env', DIM)


ghosted = True
trend = 0
ack_pct = 0

while True:
    now = time.ticks_ms()

    # 1. Everything that came in
    while True:
        host, msg = e.recv(0)
        if host is None:
            break
        if len(msg) < 3 or msg[0] != 86 or msg[1] != 82:     # not 'VR...'
            continue
        if host != peer:
            if peer is not None and time.ticks_diff(now, last_heard) < 10000:
                continue                                       # already have a friend
            # A new friend (or the old one is gone): ping it from now on
            if peer is not None:
                e.del_peer(peer)
            peer = host
            e.add_peer(peer)
            mine = None
            theirs = None
            hist = []
            acks = []
            peer_name = '?'
            toast = 'found a friend!'
            toast_until = time.ticks_add(now, 2000)
            dirty = True
        rx += 1
        last_heard = now
        last_active = now
        r = e.peers_table[host][0]
        mine = r if mine is None else mine * 0.75 + r * 0.25
        kind = msg[2]
        if kind == 72 or kind == 66:                           # 'H' hello, 'B' boop
            peer_name = msg[3:].decode()
        if kind == 80 and len(msg) >= 5 and msg[4] != 0:       # 'P' ping: what it hears us at
            theirs = msg[4] - 256 if msg[4] > 127 else msg[4]
            theirs_at = now
        if kind == 77 and len(msg) >= 4 and LR_OK and (msg[3] == 1) != lr:   # 'M' mode
            set_lr(msg[3] == 1)
            save_cfg()
            toast = 'friend: LONG RANGE ' + ('on' if lr else 'off')
            toast_until = time.ticks_add(now, 2500)
            dirty = True
        if kind == 66:
            booped_by = msg[3:].decode()
            boop_until = time.ticks_add(now, 1500)
            dirty = True
        # The two directions combined; calibration collects them raw
        sample = r if theirs is None else (r + theirs) / 2
        if cal_until:
            cal_sum += sample
            cal_n += 1
    ghosted = peer is None or time.ticks_diff(now, last_heard) > GHOST_MS
    if theirs is not None and time.ticks_diff(now, theirs_at) > GHOST_MS:
        theirs = None
    if mine is None or ghosted:
        rssi = None
    elif theirs is None:
        rssi = mine
    else:
        rssi = (mine + theirs) / 2

    # 2. Hello (to be found), pings (to measure)
    if time.ticks_diff(now, next_hello) >= 0:
        next_hello = time.ticks_add(now, HELLO_MS if ghosted else 3 * HELLO_MS)
        e.send(BROADCAST, HELLO, False)
        tx += 1
    if peer is not None and time.ticks_diff(now, next_ping) >= 0:
        next_ping = time.ticks_add(now, LOST_PING_MS if ghosted else PING_MS)
        seq = (seq + 1) & 255
        heard = 0 if mine is None else int(mine) & 255
        t0 = time.ticks_us()
        ok = e.send(peer, b'VRP' + bytes([seq, heard]))
        dt = time.ticks_diff(time.ticks_us(), t0)
        tx += 1
        acks.append(1 if ok else 0)
        if len(acks) > 20:
            acks.pop(0)
        ack_pct = sum(acks) * 100 // len(acks)
        if ok:
            ack_us = dt if ack_us == 0 else (ack_us * 3 + dt) // 4
            ack_min = dt if ack_min == 0 or dt < ack_min else ack_min
            ack_max = dt if dt > ack_max else ack_max

    # 3. History (4 samples a second) and the hot & cold trend
    if time.ticks_diff(now, next_hist) >= 0:
        next_hist = time.ticks_add(now, 250)
        if rssi is not None:
            hist.append(int(rssi))
            if len(hist) > HISTORY:
                hist.pop(0)
        trend = 0
        if len(hist) >= 12:
            recent = (hist[-1] + hist[-2] + hist[-3] + hist[-4]) / 4
            before = (hist[-9] + hist[-10] + hist[-11] + hist[-12]) / 4
            if recent - before > 2:
                trend = 1
            elif before - recent > 2:
                trend = -1

    # 4. Calibration: 3 s of samples at 1 m
    if cal_until and time.ticks_diff(now, cal_until) >= 0:
        cal_until = 0
        level = int(cal_sum / cal_n) if cal_n else 0
        if cal_n < 5:
            toast = 'no friend: not calibrated'
        elif level > -20 or level < -80:
            toast = '%d dBm at 1 m? not saved' % level      # not believable
        else:
            rssi_1m = level
            save_cfg()
            toast = '1 m = %d dBm, saved' % rssi_1m
        toast_until = time.ticks_add(now, 2500)
        dirty = True

    # 5. Buttons (also the loop's pause: up to 10 ms)
    ev = buttons.wait(10)
    if ev != buttons.NONE:
        last_active = now
    if ev == buttons.LEFT:
        if HEADLESS:
            ev = buttons.RIGHT                                 # BOOT boops
        else:
            screen = (screen + 1) % 3
            dirty = True
    if ev == buttons.LEFT_LONG or ev == buttons.RIGHT_LONG:
        other = buttons.RIGHT if ev == buttons.LEFT_LONG else buttons.LEFT
        if time.ticks_diff(combo_until, now) > 0:
            ev = buttons.NONE                                  # the combo's other button
        elif not HEADLESS and buttons.pressed(other):
            # Both held: LONG RANGE on/off, the friend first (it hears us
            # either way), so both send at the same rate
            ev = buttons.NONE
            combo_until = time.ticks_add(now, 2000)
            if not LR_OK:
                toast = 'no long range: reflash'
            else:
                told = peer is None or e.send(peer, b'VRM' + bytes([0 if lr else 1]))
                tx += 1
                set_lr(not lr)
                save_cfg()
                toast = 'LONG RANGE ' + ('on: 250 kbps' if lr else 'off: 1 Mbps')
                if not told:
                    toast += ' (friend missed it)'
            toast_until = time.ticks_add(now, 2500)
            dirty = True
    if ev == buttons.LEFT_LONG:
        cal_until = time.ticks_add(now, 3000)
        cal_sum = 0
        cal_n = 0
        toast = 'hold us 1 m apart...'
        toast_until = cal_until
        dirty = True
    if ev == buttons.RIGHT:
        e.send(peer if peer is not None else BROADCAST, BOOP, False)
        tx += 1
        toast = 'BOOP sent!'
        toast_until = time.ticks_add(now, 1200)
        dirty = True
    if ev == buttons.RIGHT_LONG:
        env = (env + 1) % len(ENVS)
        save_cfg()
        toast = 'env: %s (n=%.1f)' % (ENVS[env][0], ENVS[env][1])
        toast_until = time.ticks_add(now, 2000)
        dirty = True

    # 6. Alone and untouched: deep sleep, the last seconds counted down
    if deepsleep is not None:
        idle = time.ticks_diff(now, last_active)
        if idle >= SLEEP_MS:
            sleep_now()
        if idle >= SLEEP_MS - WARN_MS and not HEADLESS:
            toast = 'sleep in %d s: press a button' % ((SLEEP_MS - idle + 999) // 1000)
            toast_until = time.ticks_add(now, 300)

    # 7. Output
    if HEADLESS:
        # The LED: a blink per 0.1-2 s, faster when closer; a boop flashes it
        if time.ticks_diff(boop_until, now) > 0:
            period = 60
        elif rssi is None:
            period = 3000
        else:
            period = int(max(100, min(2000, distance(rssi) * 200)))
        if time.ticks_diff(now, next_blink) >= 0:
            led = not led
            if led:
                led_on()
                next_blink = time.ticks_add(now, 40 if period > 60 else period)
            else:
                led_off()
                next_blink = time.ticks_add(now, period)
        if time.ticks_diff(now, next_draw) >= 0:
            next_draw = time.ticks_add(now, 2000)
            if rssi is None:
                print('%s: %s' % (me, 'searching...' if peer is None else 'ghosted by ' + peer_name))
            else:
                d = distance(rssi)
                print('%s <-> %s  %d/%s dBm  ~%.1f m  %s  ack %d%% %d us%s' % (
                    me, peer_name, int(mine), '--' if theirs is None else '%d' % theirs,
                    d, VIBES[vibe_index(d)][1], ack_pct, ack_us, '  LR' if lr else ''))
        if booped_by:
            print('BOOPED by', booped_by)
            booped_by = ''
        if toast:
            print(toast)
            toast = ''
        continue

    if time.ticks_diff(boop_until, now) > 0:
        # Booped: the whole screen flashes for 1.5 s
        if dirty:
            display.fill(PINK)
            display.font(3)
            display.text(120 - display.text_width('BOOP!') // 2, 40, 'BOOP!', WHITE)
            display.font(2)
            display.text(120 - display.text_width('from ' + booped_by) // 2, 75, 'from ' + booped_by, WHITE)
            dirty = False
            boop_shown = True
        continue
    if boop_shown:
        boop_shown = False
        dirty = True
    if dirty:
        draw_frame()
        dirty = False
        next_draw = now
    if time.ticks_diff(now, next_draw) >= 0:
        next_draw = time.ticks_add(now, 200 if screen == 0 else 500)
        sweep = (sweep + 1) % 24
        if screen == 0:
            draw_radar()
        elif screen == 1:
            draw_scope()
        else:
            draw_stats()
        # The toast: over the hint line
        display.fill_rect(0, 124, 240, 11, BLACK)
        display.font(1)
        if cal_until:
            toast = 'hold us 1 m apart... %d' % ((time.ticks_diff(cal_until, now) + 999) // 1000)
        if time.ticks_diff(toast_until, now) > 0:
            display.text(120 - display.text_width(toast) // 2, 126, toast, display.YELLOW)
        else:
            display.text(2, 126, 'L: screen  hold: calibrate', DIM)
            display.text(150, 126, 'R: boop  hold: env', DIM)
