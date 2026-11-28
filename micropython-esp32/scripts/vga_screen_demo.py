# UI on a VGA screen from 8 GPIO pins and 6 resistors (the `vga` module):
# a palette, a dashboard, widgets, charts, shapes and fonts, an animation
# synced to the monitor, and the TTGO's TFT mirrored onto the big screen.
#
#   make flash FEATURES=tft,vga      # the TTGO T-Display (320x240, 64 colours)
#   make flash FEATURES=vga          # another ESP32 board (no Wi-Fi in a VGA build)
#   python3 tools/mpy.py run scripts/vga_screen_demo.py
#   python3 tools/vga_snapshot.py shot.png --scale 2    # a screenshot, no monitor needed
#
# Wiring (see src/vga.rs): R 26 (1k) + 25 (470R) -> VGA pin 1, G 32 + 27 ->
# pin 2, B 13 + 33 -> pin 3, HSYNC 17 -> pin 13, VSYNC 15 -> pin 14, GND ->
# pins 5-8, 10. The layout scales to vga.WIDTH x vga.HEIGHT (320x240 here).
import math
import time

import vga

W = vga.WIDTH
H = vga.HEIGHT
SCENE_MS = 6000
LOOP = False            # True: run the scenes until Ctrl-C

BG = vga.rgb(0, 0, 85)
PANEL = vga.rgb(0, 85, 170)
ACCENT = vga.rgb(255, 170, 0)
OK = vga.rgb(0, 255, 85)
TEXT = vga.WHITE
DIM = vga.rgb(85, 85, 170)
SMALL = W < 320         # a smaller screen: one font, smaller layout


def sx(x):
    return x * W // 320


def sy(y):
    return y * H // 240


def text_centre(x, y, s, color, bg=-1):
    vga.text(x - vga.text_width(s) // 2, y, s, color, bg)


def title_bar(title):
    vga.fill(BG)
    vga.fill_rect(0, 0, W, sy(18), PANEL)
    vga.font(1)
    vga.text(sx(6), sy(5), title, TEXT, -1)
    vga.hline(0, sy(18), W, ACCENT)


def clock(start):
    # Seconds since the scene started, top right
    s = '%5.1f s' % (time.ticks_diff(time.ticks_ms(), start) / 1000)
    vga.font(1)
    vga.text(W - vga.text_width(s) - sx(6), sy(5), s, TEXT, PANEL)


def button(x, y, w, h, label, pressed):
    face = ACCENT if pressed else PANEL
    vga.fill_rect(x, y, w, h, face)
    vga.rect(x, y, w, h, TEXT)
    if not pressed:
        vga.hline(x + 1, y + h, w, vga.BLACK)
        vga.vline(x + w, y + 1, h, vga.BLACK)
    text_centre(x + w // 2, y + (h - vga.font_height()) // 2, label, vga.BLACK if pressed else TEXT)


def progress(x, y, w, h, value, color):
    vga.rect(x, y, w, h, TEXT)
    fill = (w - 4) * value // 100
    vga.fill_rect(x + 2, y + 2, fill, h - 4, color)
    vga.fill_rect(x + 2 + fill, y + 2, w - 4 - fill, h - 4, vga.BLACK)


def gauge(cx, cy, r, value, label):
    # A 270-degree dial: the needle is erased by redrawing the face
    vga.fill_circle(cx, cy, r, vga.BLACK)
    vga.circle(cx, cy, r, TEXT)
    for i in range(11):
        a = math.radians(135 + i * 27)
        x0 = cx + int((r - 5) * math.cos(a))
        y0 = cy + int((r - 5) * math.sin(a))
        x1 = cx + int(r * math.cos(a))
        y1 = cy + int(r * math.sin(a))
        vga.line(x0, y0, x1, y1, DIM)
    a = math.radians(135 + value * 270 / 100)
    vga.line(cx, cy, cx + int((r - 8) * math.cos(a)), cy + int((r - 8) * math.sin(a)), ACCENT)
    vga.fill_circle(cx, cy, 3, ACCENT)
    vga.font(1)
    text_centre(cx, cy + r // 2, '%d%%' % value, TEXT, vga.BLACK)
    text_centre(cx, cy + r + 4, label, DIM)


seed = 12345


def rnd(n):
    # A small LCG: the same charts on every run
    global seed
    seed = (seed * 1103515245 + 12345) % 2147483648
    return (seed >> 8) % n


def scene_palette():
    title_bar('64 colours: 2 bits per channel')
    cols, rows = 8, 8
    cw, ch = (W - sx(20)) // cols, (H - sy(40)) // rows
    i = 0
    for r in range(4):
        for g in range(4):
            for b in range(4):
                x = sx(10) + (i % cols) * cw
                y = sy(28) + (i // cols) * ch
                vga.fill_rect(x, y, cw - 2, ch - 2, vga.rgb(r * 85, g * 85, b * 85))
                i += 1
    start = time.ticks_ms()
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        clock(start)
        time.sleep_ms(100)


def scene_dashboard():
    title_bar('Dashboard')
    labels = ['CPU', 'Memory', 'Network']
    colors = [OK, ACCENT, vga.CYAN]
    start = time.ticks_ms()
    t = 0
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        for i in range(3):
            value = int(50 + 45 * math.sin(t / 7 + i * 2))
            y = sy(30) + i * sy(26)
            vga.font(1)
            vga.text(sx(10), y + sy(3), '%-8s%3d%%' % (labels[i], value), TEXT, BG)
            progress(sx(100), y, sx(120), sy(16), value, colors[i])
        if not SMALL:
            gauge(sx(80), sy(170), sy(40), int(50 + 49 * math.sin(t / 11)), 'Load')
            gauge(sx(240), sy(170), sy(40), int(50 + 49 * math.cos(t / 9)), 'Fan')
        clock(start)
        t += 1
        vga.wait_vsync()


def scene_widgets():
    title_bar('Widgets')
    message = 'Hello from micropython-rs!'
    vga.font(1)
    start = time.ticks_ms()
    frame = 0
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        # Buttons: one "pressed" in turn
        for i in range(3):
            button(sx(10) + i * sx(100), sy(30), sx(90), sy(24), ['OK', 'Cancel', 'Retry'][i], (frame // 10) % 3 == i)
        # A checkbox that toggles
        on = (frame // 15) % 2 == 0
        vga.fill_rect(sx(10), sy(70), sy(12), sy(12), vga.BLACK)
        vga.rect(sx(10), sy(70), sy(12), sy(12), TEXT)
        if on:
            vga.line(sx(12), sy(76), sx(15), sy(80), OK)
            vga.line(sx(15), sy(80), sx(20), sy(72), OK)
        vga.text(sx(28), sy(72), 'Wi-Fi enabled ', TEXT, BG)
        # A slider
        pos = int((math.sin(frame / 12) + 1) / 2 * sx(200))
        vga.fill_rect(sx(10), sy(98), sx(220), sy(10), BG)
        vga.hline(sx(10), sy(103), sx(210), DIM)
        vga.fill_rect(sx(10) + pos, sy(98), sx(10), sy(10), ACCENT)
        vga.text(sx(240), sy(100), '%3d  ' % (pos * 100 // sx(200)), TEXT, BG)
        # A text box that types, with a blinking cursor
        n = min(len(message), frame // 2)
        vga.fill_rect(sx(10), sy(124), sx(300), sy(20), vga.BLACK)
        vga.rect(sx(10), sy(124), sx(300), sy(20), TEXT)
        vga.text(sx(14), sy(129), message[:n], TEXT, vga.BLACK)
        if frame % 10 < 5:
            vga.vline(sx(14) + vga.text_width(message[:n]), sy(127), sy(14), ACCENT)
        clock(start)
        frame += 1
        vga.wait_vsync()


def scene_charts():
    title_bar('Charts')
    bars = [rnd(100) for i in range(12)]
    base = sy(130)
    bw = (W - sx(20)) // 12
    start = time.ticks_ms()
    # Bars grow to their values
    for step in range(21):
        for i in range(12):
            h = bars[i] * step // 20 * sy(90) // 100
            x = sx(10) + i * bw
            vga.fill_rect(x, base - sy(90), bw - 3, sy(90) - h, BG)
            vga.fill_rect(x, base - h, bw - 3, h, vga.rgb(0, 85 + bars[i] * 170 // 100, 255 - bars[i] * 2))
        vga.wait_vsync()
    vga.hline(sx(8), base, W - sx(16), TEXT)
    # A sparkline that scrolls: the oldest point drops off the left
    points = [sy(40)] * 64
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        points.pop(0)
        points.append(sy(20) + rnd(sy(40)))
        vga.fill_rect(sx(10), sy(150), W - sx(20), sy(70), vga.BLACK)
        step = (W - sx(20)) // 63
        for i in range(63):
            vga.line(sx(10) + i * step, sy(150) + points[i], sx(10) + (i + 1) * step, sy(150) + points[i + 1], OK)
        clock(start)
        vga.wait_vsync()


def scene_shapes():
    title_bar('Shapes and fonts')
    y = sy(26)
    for size in ([1] if SMALL else [1, 2, 3]):
        vga.font(size)
        vga.text(sx(10), y, 'Font %d: micropython-rs' % size, TEXT, -1)
        y += vga.font_height() + 2
    for i in range(16):
        vga.line(sx(10), H - sy(10), sx(10) + i * sx(9), y + sy(10), vga.rgb(i * 16, 255 - i * 16, 128))
    vga.fill_triangle(sx(170), H - sy(20), sx(230), H - sy(20), sx(200), y + sy(20), vga.MAGENTA)
    vga.triangle(sx(170), H - sy(20), sx(230), H - sy(20), sx(200), y + sy(20), TEXT)
    vga.fill_circle(sx(270), y + sy(55), sy(30), vga.ORANGE)
    vga.circle(sx(270), y + sy(55), sy(38), vga.YELLOW)
    start = time.ticks_ms()
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        clock(start)
        time.sleep_ms(100)


def scene_balls():
    title_bar('Animation (synced to the monitor)')
    balls = []
    for i in range(6):
        balls.append([sx(20 + rnd(280)), sy(40 + rnd(180)), 1 + rnd(3), 1 + rnd(3), sy(6 + rnd(8)),
                      vga.rgb(85 + rnd(170), 85 + rnd(170), 85 + rnd(170))])
    start = time.ticks_ms()
    frames = 0
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        vga.wait_vsync()
        for b in balls:
            vga.fill_circle(b[0], b[1], b[4], BG)
            b[0] += b[2]
            b[1] += b[3]
            if b[0] - b[4] < 0 or b[0] + b[4] >= W:
                b[2] = -b[2]
            if b[1] - b[4] < sy(20) or b[1] + b[4] >= H:
                b[3] = -b[3]
            vga.fill_circle(b[0], b[1], b[4], b[5])
        frames += 1
        if frames % 30 == 0:
            clock(start)
    fps = frames * 1000 / time.ticks_diff(time.ticks_ms(), start)
    print('animation: %.1f frames/s (the monitor: 59.9)' % fps)


def scene_mirror():
    try:
        import display
    except ImportError:
        return              # no TFT on this board
    vga.mirror(True)
    display.font(1)
    display.fill(display.BLACK)
    display.fill_rect(0, 0, display.WIDTH, 16, display.rgb(0, 85, 170))
    display.text(4, 3, 'TFT, mirrored on VGA', display.WHITE, display.rgb(0, 85, 170))
    start = time.ticks_ms()
    n = 0
    while time.ticks_diff(time.ticks_ms(), start) < SCENE_MS:
        display.fill_circle(30 + n * 7 % 180, 70, 12, display.rgb(n * 40 % 256, 128, 255 - n * 40 % 256))
        display.text(4, 110, 'frame %d ' % n, display.YELLOW, display.BLACK)
        n += 1
        time.sleep_ms(150)
    vga.mirror(False)


vga.init()
print('VGA %dx%d: 640x480 at 60 Hz' % (W, H))
while True:
    for scene in [scene_palette, scene_dashboard, scene_widgets, scene_charts, scene_shapes, scene_balls, scene_mirror]:
        t = time.ticks_ms()
        scene()
        print('%s: %d ms' % (scene.__name__ if hasattr(scene, '__name__') else 'scene', time.ticks_diff(time.ticks_ms(), t)))
    if not LOOP:
        break
title_bar('micropython-rs on VGA')
vga.font(1 if SMALL else 3)
text_centre(W // 2, H // 2 - 10, 'The end', ACCENT)
