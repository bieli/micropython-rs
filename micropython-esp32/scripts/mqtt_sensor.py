# MQTT sensor on an ESP32 (FEATURES=wifi; on a TTGO T-Display FEATURES=tft,wifi):
# publishes the board's battery voltage, Wi-Fi signal and uptime to an MQTT
# broker (Mosquitto, Home Assistant's add-on...) every EVERY_S seconds, and
# takes commands: the screen's backlight on/off.
#
#   <NAME>/state              {"battery_mv": 4105, "rssi_dbm": -61, "uptime_s": 120}
#   <NAME>/status             online / offline (retained; offline is the last
#                             will: the broker sends it if the board vanishes)
#   <NAME>/backlight/set      send ON or OFF to switch the backlight
#   <NAME>/backlight          ON / OFF, the backlight now (retained)
#
# With HOME_ASSISTANT, the board announces itself (MQTT discovery): a device
# with three sensors and a backlight switch shows up in Home Assistant.
# Watch it from a PC:  mosquitto_sub -h <broker> -t '<NAME>/#' -v
#
# The TTGO's LEFT button publishes at once. Wi-Fi or broker gone: it tries
# again every 10 s. Make it the board's boot program:
#   python3 tools/mpy.py save scripts/mqtt_sensor.py
import network
import time
from umqtt.simple import MQTTClient

WIFI_SSID = 'my-iot-network'
WIFI_PASSWORD = 'change-me'
BROKER = '192.168.1.10'       # the broker's address (or name)
BROKER_USER = None            # and its user and password, if it has them
BROKER_PASSWORD = None
NAME = 'esp32-sensor'         # the topics' prefix, the device's name
EVERY_S = 30
HOME_ASSISTANT = True

try:
    import display
    import buttons
except ImportError:
    display = None            # a board without the TTGO's screen and buttons

backlight = 1
started = time.ticks_ms()
uid = ''.join('%02x' % b for b in wifi_mac())


def wifi_up(wlan):
    if wlan.isconnected():
        return
    wlan.active(True)
    print('joining', WIFI_SSID)
    wlan.connect(WIFI_SSID, WIFI_PASSWORD)
    t = time.ticks_ms()
    while not wlan.isconnected():
        if time.ticks_diff(time.ticks_ms(), t) > 20000:
            raise OSError('no Wi-Fi: status %d' % wlan.status())
        time.sleep_ms(100)
    print('address', wlan.ifconfig()[0])


def command(topic, msg):
    global backlight
    if topic == (NAME + '/backlight/set').encode():
        backlight = 1 if msg.upper() == b'ON' else 0
        if display:
            display.backlight(backlight)
        client.publish(NAME + '/backlight', 'ON' if backlight else 'OFF', retain=True)


def announce():
    # Home Assistant's MQTT discovery: one config message per entity
    dev = '"device": {"identifiers": ["%s"], "name": "%s"}, "availability_topic": "%s/status"' % (
        uid, NAME, NAME)
    for key, unit, cls in (('battery_mv', 'mV', 'voltage'),
                           ('rssi_dbm', 'dBm', 'signal_strength'),
                           ('uptime_s', 's', 'duration')):
        client.publish('homeassistant/sensor/%s_%s/config' % (uid, key),
                       '{"name": "%s", "state_topic": "%s/state", "value_template": "{{ value_json.%s }}", '
                       '"unit_of_measurement": "%s", "device_class": "%s", "unique_id": "%s_%s", %s}'
                       % (key, NAME, key, unit, cls, uid, key, dev), retain=True)
    client.publish('homeassistant/switch/%s_backlight/config' % uid,
                   '{"name": "backlight", "command_topic": "%s/backlight/set", "state_topic": "%s/backlight", '
                   '"unique_id": "%s_backlight", %s}' % (NAME, NAME, uid, dev), retain=True)


def connect():
    c = MQTTClient(NAME + '-' + uid, BROKER, user=BROKER_USER, password=BROKER_PASSWORD,
                   keepalive=EVERY_S * 2)
    c.set_last_will(NAME + '/status', 'offline', retain=True)
    c.connect(timeout=10)
    c.set_callback(command)
    return c


wlan = network.WLAN(network.STA_IF)
client = None
due = time.ticks_ms()
while True:
    try:
        if client is None:
            wifi_up(wlan)
            client = connect()
            client.publish(NAME + '/status', 'online', retain=True)
            client.publish(NAME + '/backlight', 'ON' if backlight else 'OFF', retain=True)
            if HOME_ASSISTANT:
                announce()
            client.subscribe(NAME + '/backlight/set')
            print('connected to', BROKER)
        now = time.ticks_ms()
        if display and buttons.get() == buttons.LEFT:
            due = now
        if time.ticks_diff(now, due) >= 0:
            state = '{"battery_mv": %d, "rssi_dbm": %d, "uptime_s": %d}' % (
                battery_mv(), wlan.status('rssi'), time.ticks_diff(now, started) // 1000)
            client.publish(NAME + '/state', state)
            print(state)
            due = time.ticks_add(now, EVERY_S * 1000)
        client.check_msg()            # a command waiting: command() runs
        time.sleep_ms(50)
    except OSError as e:
        print('lost the connection:', e, '- again in 10 s')
        if client:
            try:
                client.sock.close()
            except OSError:
                pass
        client = None
        time.sleep(10)
