# Web server on an ESP32 (FEATURES=wifi; on a TTGO T-Display FEATURES=tft,wifi):
# a page with the board's uptime, battery and Wi-Fi signal, buttons that
# switch the screen's backlight, and the same as JSON at /api for scripts.
#
# With WIFI_SSID set, the board joins that network and prints its address;
# with WIFI_SSID = '' it starts its own access point (AP_SSID): join it
# with a phone and open http://192.168.4.1/
#
#   http://<board>/                 the page (refreshes every 10 s)
#   http://<board>/api              {"uptime_s": 61, "battery_mv": 4105, ...}
#   http://<board>/backlight?on=0   the screen's backlight off (1: on)
#
# It answers one request at a time, and takes 2 connections waiting (the
# board's memory: more at once are refused; a browser's page fits).
#
# Make it the board's boot program: python3 tools/mpy.py save scripts/web_server.py
import network
import socket
import time

WIFI_SSID = ''                # '' : the board's own access point
WIFI_PASSWORD = ''
AP_SSID = 'esp32-web'
AP_PASSWORD = 'micropython'   # 8-63 characters ('' : an open network)

try:
    import display
except ImportError:
    display = None            # a board without the TTGO's screen

backlight = 1
requests = 0
started = time.ticks_ms()


def start_wifi():
    if WIFI_SSID:
        wlan = network.WLAN(network.STA_IF)
        wlan.active(True)
        if not wlan.isconnected():
            print('joining', WIFI_SSID)
            wlan.connect(WIFI_SSID, WIFI_PASSWORD)
            t = time.ticks_ms()
            while not wlan.isconnected():
                if time.ticks_diff(time.ticks_ms(), t) > 20000:
                    raise OSError('no Wi-Fi: status %d' % wlan.status())
                time.sleep_ms(100)
        return wlan, wlan.ifconfig()[0]
    ap = network.WLAN(network.AP_IF)
    ap.active(True)
    ap.config(essid=AP_SSID, password=AP_PASSWORD,
              authmode=network.AUTH_WPA2_PSK if AP_PASSWORD else network.AUTH_OPEN)
    print('access point', AP_SSID, AP_PASSWORD)
    return None, ap.ifconfig()[0]


def status(wlan):
    # the readings, as JSON
    rssi = wlan.status('rssi') if wlan else 0
    return '{"uptime_s": %d, "battery_mv": %d, "rssi_dbm": %d, "backlight": %d, "requests": %d}' % (
        time.ticks_diff(time.ticks_ms(), started) // 1000, battery_mv(), rssi, backlight, requests)


def page(wlan):
    up = time.ticks_diff(time.ticks_ms(), started) // 1000
    rows = (('Uptime', '%d:%02d:%02d' % (up // 3600, up // 60 % 60, up % 60)),
            ('Battery', '%.2f V' % (battery_mv() / 1000)),
            ('Wi-Fi', ('%d dBm' % wlan.status('rssi')) if wlan else 'access point ' + AP_SSID),
            ('Backlight', 'on' if backlight else 'off'),
            ('Requests', str(requests)))
    html = ('<!doctype html><html><head><meta charset="utf-8">'
            '<meta name="viewport" content="width=device-width">'
            '<meta http-equiv="refresh" content="10"><title>ESP32</title>'
            '<style>body{font-family:sans-serif;margin:2em}td{padding:4px 12px}'
            'a{display:inline-block;padding:8px 16px;margin:4px;background:#246;color:#fff;'
            'text-decoration:none;border-radius:6px}</style></head><body><h2>ESP32</h2><table>')
    for name, value in rows:
        html += '<tr><td>%s</td><td><b>%s</b></td></tr>' % (name, value)
    return html + ('</table><p><a href="/backlight?on=1">Backlight on</a>'
                   '<a href="/backlight?on=0">Backlight off</a> <a href="/api">JSON</a></p>'
                   '</body></html>')


def serve(conn, wlan):
    global backlight, requests
    conn.settimeout(5)
    line = conn.readline()            # b'GET /path HTTP/1.1\r\n'
    while True:                       # the headers: not needed here
        h = conn.readline()
        if not h or h == b'\r\n':
            break
    parts = line.split()
    path = parts[1].decode() if len(parts) > 1 else '/'
    requests += 1
    head, kind = 'HTTP/1.0 200 OK\r\n', 'text/html'
    if path.startswith('/backlight'):
        backlight = 0 if path.endswith('on=0') else 1
        if display:
            display.backlight(backlight)
        head, body = 'HTTP/1.0 303 See Other\r\nLocation: /\r\n', ''
    elif path == '/api':
        kind, body = 'application/json', status(wlan)
    elif path == '/':
        body = page(wlan)
    else:
        head, body = 'HTTP/1.0 404 Not Found\r\n', 'not found'
    body = body.encode()
    conn.write(('%sContent-Type: %s\r\nContent-Length: %d\r\nConnection: close\r\n\r\n'
                % (head, kind, len(body))).encode())
    conn.write(body)


wlan, ip = start_wifi()
srv = socket.socket()
srv.bind(('0.0.0.0', 80))
srv.listen(2)
srv.settimeout(1)               # (the loop goes round every second)
print('open http://%s/' % ip)
while True:
    try:
        conn, addr = srv.accept()
    except OSError:
        continue                # no one came in that second
    try:
        serve(conn, wlan)
    except OSError as e:
        print('request from', addr[0], 'failed:', e)
    conn.close()
