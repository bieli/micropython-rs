# ESP-NOW between two (or more) boards, with no access point: run this same
# script on each (firmware built with FEATURES=espnow, e.g.
# `make flash FEATURES=tft,espnow`). Each board broadcasts a counter every
# second and prints what the others send, with their signal strength; the
# first board heard from also gets a direct (unicast) message, which it
# acknowledges.
import network
import espnow
import time

CHANNEL = 1                         # the same on every board

sta = network.WLAN(network.STA_IF)
sta.active(True)                    # ESP-NOW needs an active interface
sta.config(channel=CHANNEL)
mac = sta.config('mac')
print('this board:', ':'.join('%02x' % b for b in mac), 'channel', sta.config('channel'))

e = espnow.ESPNow()
e.active(True)
BROADCAST = b'\xff' * 6
e.add_peer(BROADCAST)

friend = None
count = 0
last = time.ticks_ms()
while True:
    host, msg = e.recv(100)         # up to 100 ms, then (None, None)
    if host is not None:
        rssi = e.peers_table[host][0]
        print('from', ':'.join('%02x' % b for b in host), rssi, 'dBm:', msg)
        if friend is None and host != mac:
            friend = host
            e.add_peer(friend)
    if time.ticks_diff(time.ticks_ms(), last) >= 1000:
        last = time.ticks_ms()
        count += 1
        e.send(BROADCAST, 'hello %d' % count)
        if friend is not None:
            ok = e.send(friend, 'direct %d' % count)    # True: acknowledged
            if not ok:
                print('no answer from the friend')
        print('stats', e.stats())
