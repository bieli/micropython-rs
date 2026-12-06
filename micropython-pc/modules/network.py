# network on a PC: the station's scan() with the PC's Wi-Fi card (see
# micropython-pc/src/wifi.rs), the same as on the boards, so their Wi-Fi
# scanner runs unchanged:
#
#   import network
#   wlan = network.WLAN(network.STA_IF)
#   wlan.active(True)
#   for ssid, bssid, channel, rssi, security, hidden in wlan.scan():
#       print(ssid, rssi)
#
# The PC's own network connects it: no connect() or access point here.

STA_IF = 0
AP_IF = 1

AUTH_OPEN = 0
AUTH_WEP = 1
AUTH_WPA_PSK = 2
AUTH_WPA2_PSK = 3
AUTH_WPA_WPA2_PSK = 4
AUTH_WPA2_ENTERPRISE = 5
AUTH_WPA3_PSK = 6
AUTH_WPA2_WPA3_PSK = 7


class WLAN:
    IF_STA = 0
    SEC_OPEN = 0
    SEC_WEP = 1
    SEC_WPA = 2
    SEC_WPA2 = 3
    SEC_WPA_WPA2 = 4
    SEC_WPA2_ENT = 5
    SEC_WPA3 = 6
    SEC_WPA2_WPA3 = 7

    def __init__(self, interface_id=STA_IF):
        if interface_id != STA_IF:
            raise ValueError('a PC has only the station (network.STA_IF)')
        self._active = False

    def active(self, is_active=None):
        if is_active is not None:
            self._active = bool(is_active)
        return self._active

    def scan(self):
        # [(ssid, bssid, channel, RSSI, security, hidden)], as on MicroPython
        # (it takes a few seconds: the card listens on every channel)
        if not self._active:
            raise OSError('Wi-Fi is off: call active(True) first')
        return wifi_scan()
