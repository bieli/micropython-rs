# umqtt.simple: an MQTT 3.1.1 client with the API of micropython-lib's
# umqtt.simple, over `socket` (Wi-Fi on the ESP32, the W5500 on the RP2040,
# the OS on a PC). QoS 0 and 1, retained messages, a last will, user and
# password; no TLS.
#
#   from umqtt.simple import MQTTClient
#   c = MQTTClient('ttgo-1', '192.168.1.10')        # port 1883
#   c.connect()
#   c.publish(b'home/room/temp', b'21.5', retain=True)
#   def got(topic, msg):
#       print(topic, msg)
#   c.set_callback(got)
#   c.subscribe(b'home/room/set')
#   while True:
#       c.check_msg()            # a message waiting: got() runs (no wait)
#       ...                      # or c.wait_msg(): waits for one
#   c.disconnect()
#
# keepalive=s: call c.ping() at least every s seconds while idle (the
# broker drops a client that stays silent 1.5 * keepalive). Topics and
# messages: bytes or str. MQTTClient(..., ssl=True) raises: no TLS here.

import socket


class MQTTException(Exception):
    pass


def _str(s):
    return s.encode() if isinstance(s, str) else bytes(s)


def _field(b):
    # a length-prefixed string
    return bytes([len(b) >> 8, len(b) & 255]) + b


class MQTTClient:
    def __init__(self, client_id, server, port=0, user=None, password=None,
                 keepalive=0, ssl=False):
        if ssl:
            raise MQTTException('no TLS here')
        self.client_id = _str(client_id)
        self.server = server
        self.port = port or 1883
        self.user = user
        self.pswd = password
        self.keepalive = keepalive
        self.sock = None
        self.cb = None
        self.pid = 0
        self.lw_topic = None
        self.lw_msg = None
        self.lw_qos = 0
        self.lw_retain = False

    def _send(self, op, body):
        # a packet: its type, the remaining length (7 bits a byte), the body
        n = len(body)
        head = bytes([op])
        while True:
            b = n & 127
            n >>= 7
            head += bytes([b | 128 if n else b])
            if not n:
                break
        self.sock.write(head + body)

    def _recv_len(self):
        n = 0
        shift = 0
        while True:
            b = self.sock.read(1)[0]
            n |= (b & 127) << shift
            if not b & 128:
                return n
            shift += 7

    def set_callback(self, f):
        self.cb = f

    def set_last_will(self, topic, msg, retain=False, qos=0):
        self.lw_topic = _str(topic)
        self.lw_msg = _str(msg)
        self.lw_qos = qos
        self.lw_retain = retain

    def connect(self, clean_session=True, timeout=None):
        addr = socket.getaddrinfo(self.server, self.port)[0][-1]
        self.sock = socket.socket()
        self.sock.settimeout(timeout)
        self.sock.connect(addr)
        flags = 2 if clean_session else 0
        body = b''
        if self.lw_topic:
            flags |= 4 | self.lw_qos << 3 | (32 if self.lw_retain else 0)
            body += _field(self.lw_topic) + _field(self.lw_msg)
        if self.user is not None:
            flags |= 128
            body += _field(_str(self.user))
            if self.pswd is not None:
                flags |= 64
                body += _field(_str(self.pswd))
        head = b'\x00\x04MQTT\x04' + bytes([flags, self.keepalive >> 8, self.keepalive & 255])
        self._send(0x10, head + _field(self.client_id) + body)
        resp = self.sock.read(4)
        if len(resp) < 4 or resp[0] != 0x20 or resp[1] != 2:
            raise MQTTException('no CONNACK')
        if resp[3]:
            raise MQTTException(resp[3])    # 5: not authorized, 4: bad user/password...
        return resp[2] & 1                  # a session was there already

    def disconnect(self):
        try:
            self.sock.write(b'\xe0\x00')
        finally:
            self.sock.close()
            self.sock = None

    def ping(self):
        self.sock.write(b'\xc0\x00')

    def publish(self, topic, msg, retain=False, qos=0):
        topic = _str(topic)
        msg = _str(msg)
        body = _field(topic)
        if qos:
            self.pid = self.pid % 65535 + 1
            pid = self.pid
            body += bytes([pid >> 8, pid & 255])
        self._send(0x30 | qos << 1 | (1 if retain else 0), body + msg)
        if qos == 1:
            # wait for its PUBACK; other messages meanwhile go to the callback
            while True:
                op = self.wait_msg()
                if op == 0x40:
                    rest = self.sock.read(3)
                    if rest[0] == 2 and rest[1] << 8 | rest[2] == pid:
                        return
        elif qos == 2:
            raise MQTTException('QoS 2 is not supported')

    def subscribe(self, topic, qos=0):
        if self.cb is None:
            raise MQTTException('set_callback() first')
        self.pid = self.pid % 65535 + 1
        pid = self.pid
        self._send(0x82, bytes([pid >> 8, pid & 255]) + _field(_str(topic)) + bytes([qos]))
        while True:
            op = self.wait_msg()
            if op == 0x90:
                rest = self.sock.read(4)
                if rest[1] << 8 | rest[2] == pid:
                    if rest[3] == 0x80:
                        raise MQTTException('subscription refused')
                    return

    def wait_msg(self):
        # One packet: a message goes to the callback (None returned); for
        # anything else, its first byte (the caller reads the rest). None
        # when non-blocking (check_msg) and nothing came.
        res = self.sock.read(1)
        self.sock.setblocking(True)
        if res is None:
            return None
        if res == b'':
            raise OSError(-1)               # the broker closed the connection
        op = res[0]
        if op == 0xD0:                      # PINGRESP
            self.sock.read(1)
            return None
        if op & 0xF0 != 0x30:
            return op
        n = self._recv_len()
        tlen = self.sock.read(2)
        tlen = tlen[0] << 8 | tlen[1]
        topic = self.sock.read(tlen)
        n -= tlen + 2
        pid = 0
        if op & 6:
            p = self.sock.read(2)
            pid = p[0] << 8 | p[1]
            n -= 2
        msg = self.sock.read(n)
        self.cb(topic, msg)
        if op & 6 == 2:
            self.sock.write(bytes([0x40, 2, pid >> 8, pid & 255]))
        elif op & 6 == 4:
            raise MQTTException('QoS 2 is not supported')
        return None

    def check_msg(self):
        # A message waiting: its callback runs; otherwise returns at once
        self.sock.setblocking(False)
        return self.wait_msg()
