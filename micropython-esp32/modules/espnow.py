# espnow: MicroPython's espnow module (its ESP32 port's ESPNow class), in
# Python on top of the firmware's espnow_* functions (the `espnow` feature).
#
#   import network, espnow
#   sta = network.WLAN(network.STA_IF)
#   sta.active(True)                     # ESP-NOW needs an active interface
#   e = espnow.ESPNow()
#   e.active(True)
#   peer = b'\x24\x0a\xc4\x12\x34\x56'   # the other board's sta.config('mac')
#   e.add_peer(peer)
#   e.send(peer, 'hello')                # True: the peer acknowledged it
#   host, msg = e.recv(1000)             # (None, None) after 1 s without one
#
# Broadcast: e.add_peer(b'\xff' * 6), then e.send(b'\xff' * 6, msg).
# Both boards must be on the same channel: sta.config(channel=6) while the
# station isn't connected (a connected station takes its access point's).
#
# recv() waits with sleep_ms(): Ctrl-C, the watchdog, Pin.irq/Timer callbacks
# and Wi-Fi go on meanwhile. Not here: iterating over an ESPNow object and
# recvinto() (the interpreter has neither __iter__ nor bytearray); rxbuf= is
# accepted and ignored (the driver keeps the last 10 messages), and stats()
# counts no dropped messages.

MAX_DATA_LEN = 250
KEY_LEN = 16
MAX_TOTAL_PEER_NUM = 20
MAX_ENCRYPT_PEER_NUM = 6

# One radio: every ESPNow() shares the settings and the peers' signal
_config = {'timeout_ms': 300000, 'rxbuf': 526}
_peers_table = {}


class ESPNow:
    def __init__(self):
        # {mac: [rssi, ticks_ms()]} of each peer heard from, as on MicroPython
        self.peers_table = _peers_table

    def active(self, flag=None):
        if flag is None:
            return bool(espnow_active())
        _peers_table.clear()
        return bool(espnow_active(1 if flag else 0))

    def config(self, *args, **kwargs):
        if kwargs:
            for k in kwargs:
                if k == 'rate':
                    # ESP-IDF's wifi_phy_rate_t: 0 1 Mbps (the default), 11
                    # 6 Mbps, 12 54 Mbps, 41/42 long range 250/500 kbps.
                    # Write-only, as on MicroPython
                    espnow_rate(kwargs[k])
                elif k in _config:
                    _config[k] = kwargs[k]
                else:
                    raise ValueError('unknown config param')
            return
        if len(args) != 1:
            raise TypeError('config() takes one parameter name')
        if args[0] in _config:
            return _config[args[0]]
        raise ValueError('unknown config param')

    def send(self, mac, msg=None, sync=True):
        # send(msg): to every peer
        if msg is None:
            mac, msg = None, mac
        if mac is not None:
            return bool(espnow_send(mac, msg, 1 if sync else 0))
        ok = True
        for peer in espnow_get_peers():
            if not espnow_send(peer[0], msg, 1 if sync else 0):
                ok = False
        return ok

    def recv(self, timeout_ms=None):
        # [mac, msg], or [None, None] when timeout_ms passes (0: don't wait,
        # negative: forever; default config('timeout_ms'), 5 minutes)
        if timeout_ms is None:
            timeout_ms = _config['timeout_ms']
        start = ticks_ms()
        while True:
            got = espnow_recv()
            if got is not None:
                mac, msg, rssi = got
                _peers_table[mac] = [rssi, ticks_ms()]
                return [mac, msg]
            if timeout_ms >= 0 and ticks_diff(ticks_ms(), start) >= timeout_ms:
                return [None, None]
            sleep_ms(1)

    irecv = recv

    def any(self):
        return bool(espnow_any())

    # The firmware's functions as they are (no function slots taken)
    # (tx_pkts, tx_responses, tx_failures, rx_packets, rx_dropped)
    stats = staticmethod(espnow_stats)
    set_pmk = staticmethod(espnow_set_pmk)

    def add_peer(self, mac, lmk=None, channel=0, ifidx=0, encrypt=None):
        # ifidx 0: the station's interface (network.STA_IF), 1: the access point's
        if encrypt is None:
            encrypt = lmk is not None
        espnow_add_peer(mac, lmk or b'', channel, ifidx, 1 if encrypt else 0)

    def mod_peer(self, mac, lmk=None, channel=0, ifidx=0, encrypt=None):
        if encrypt is None:
            encrypt = lmk is not None
        espnow_mod_peer(mac, lmk or b'', channel, ifidx, 1 if encrypt else 0)

    del_peer = staticmethod(espnow_del_peer)
    # (mac, lmk, channel, ifidx, encrypt)
    get_peer = staticmethod(espnow_get_peer)
    get_peers = staticmethod(espnow_get_peers)
    # (total, encrypted)
    peer_count = staticmethod(espnow_peer_count)
