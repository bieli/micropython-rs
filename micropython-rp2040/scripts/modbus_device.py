# A Modbus TCP device (server, "slave") on the W5500-EVB-Pico: a simulated
# PLC with inputs, outputs, counters and free ranges for bandwidth tests.
# The firmware answers the requests (lan_modbus_*); this script is the plant.
#
#   micropython-esp32/tools/mpy.py --port /dev/ttyACM0 run  modbus_device.py
#   micropython-esp32/tools/mpy.py --port /dev/ttyACM0 save modbus_device.py   # at every boot
#   micropython-rp2040/tools/modbus_test.py ADDRESS      # checks it and measures it
#
# Functions: 1, 2 (read coils, discrete inputs), 3, 4 (read holding, input
# registers), 5, 6, 15, 16 (write one, several), 22 (mask write), 23 (write
# and read), 43/14 (device identification). Others: exception 1.
#
# Addresses as on the wire, from 0 (a tool that counts 40001.. shows +1):
#   coils 0-1999 (read, write)      0 the board's LED, 1 motor on, the rest free
#   discrete inputs 0-1999 (read)   0 motor running, 1 speed reached, 2 tank
#                                   high, 3 toggles every second, 16-31 coils
#                                   0-15 read back, 32- a pattern (bits of 0xA5)
#   holding registers 0-3999 (r/w)  0 motor set speed (rpm), 1 answer delay
#                                   (ms, up to 2000: a slower device), the rest
#                                   free
#   input registers 0-3999 (read)   0-1 uptime (s), 2 chip temperature (0.1 C),
#                                   3 tank temperature (0.1 C), 4 pressure
#                                   (mbar), 5 tank level (0.1 %), 6 motor speed
#                                   (rpm), 7 clients, 8-9 requests, 10-11 bytes
#                                   received, 12-13 bytes sent, 14-15
#                                   exceptions, 16-17 tank temperature
#                                   (float32), 100-3999 their own address
# 32-bit values: the high word first.
#
# Modbus has no passwords and no encryption: whoever reaches port 502 can
# write. Keep it in a separate network, or name the clients in ALLOW.

import math
import network
import struct
import time
from machine import Pin, WDT

PORT = 502
STATIC_IP = None        # ('192.168.0.50', '255.255.255.0', '192.168.0.1', '8.8.8.8'); None: DHCP
ALLOW = ()              # the clients' addresses: ('192.168.0.10',); (): everybody
READ_ONLY = False       # True: every write gets exception 1
CLIENTS = 5             # at once (the chip's sockets for scripts)
IDLE_S = 60             # a client silent for so long is disconnected; 0: never
WATCHDOG_MS = 0         # 8000 for a saved main.py: a stuck board restarts

COILS = 1               # the tables, by the function that reads them
DISCRETE = 2
HOLDING = 3
INPUT = 4

led = Pin(25, Pin.OUT)
wdt = WDT(timeout=WATCHDOG_MS) if WATCHDOG_MS else None

nic = network.WIZNET5K()
nic.active(True)
while not nic.isconnected():
    if wdt:
        wdt.feed()
    if STATIC_IP:
        nic.ifconfig(STATIC_IP)
        time.sleep(1)
    else:
        try:
            nic.ifconfig('dhcp')
        except OSError:
            print('no cable or no DHCP server, trying again')

lan_modbus_start(PORT, CLIENTS, READ_ONLY, IDLE_S)
for ip in ALLOW:
    lan_modbus_allow(ip)
for a in range(100, 4000, 100):
    lan_modbus_write(INPUT, a, b''.join([struct.pack('>H', a + i) for i in range(100)]))
lan_modbus_write(DISCRETE, 32, b'\xa5' * 246)
lan_modbus_set(HOLDING, 0, 1500)
print('Modbus TCP device on', nic.ifconfig()[0], 'port', PORT)

start = time.time()
speed = 0
level = 500.0
clients = 0
while True:
    # The requests, as they come; then one step of the plant, in pieces:
    # a request waits for at most one of them (a few ms)
    delay = min(lan_modbus_get(HOLDING, 1), 2000)
    lan_modbus_poll(100, delay)
    if wdt:
        wdt.feed()

    # A motor that follows its set speed and fills a tank, which empties by itself
    want = lan_modbus_get(HOLDING, 0) if lan_modbus_get(COILS, 1) else 0
    speed += max(-150, min(150, want - speed))
    level = max(0.0, min(1000.0, level + speed / 1000.0 - 1.0))
    lan_modbus_poll(0, delay)
    s = time.time() - start
    temp = 60.0 + 15.0 * math.sin(s / 20.0)
    celsius = cpu_temp()        # in tenths already
    lan_modbus_poll(0, delay)
    stats = lan_modbus_stats()
    block = struct.pack('>IhHHHHHIIIIf', s, celsius, int(temp * 10), 1000 + speed // 2, int(level), speed,
                        stats[0], stats[1] & 0xFFFFFFFF, stats[2] & 0xFFFFFFFF, stats[3] & 0xFFFFFFFF,
                        stats[4] & 0xFFFFFFFF, temp)
    lan_modbus_write(INPUT, 0, block)
    lan_modbus_poll(0, delay)
    flags = (1 if speed else 0) | (2 if speed and speed == want else 0) | (4 if level > 900 else 0) | (s & 1) << 3
    lan_modbus_write(DISCRETE, 0, bytes([flags]))
    lan_modbus_write(DISCRETE, 16, lan_modbus_read(COILS, 0, 16))
    led.value(lan_modbus_get(COILS, 0))
    if stats[0] != clients:
        clients = stats[0]
        print('clients:', clients, 'requests:', stats[1])
