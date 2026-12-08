# socket (usocket): MicroPython's socket module on the W5500-EVB-Pico, over
# the W5500's hardware sockets (the firmware's lan_* functions). TCP clients
# and servers, UDP; 5 sockets for scripts at once (TCP and UDP together: the
# chip has 8, DHCP, DNS and NTP keep 3).
#
#   import socket
#   addr = socket.getaddrinfo('example.com', 80)[0][-1]
#   s = socket.socket()
#   s.connect(addr)
#   s.send(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
#   print(s.recv(512))
#   s.close()
#
#   srv = socket.socket()              # a server: one listening socket,
#   srv.bind(('0.0.0.0', 80))          # one socket per connection
#   srv.listen(1)
#   conn, addr = srv.accept()
#
# readinto(), recv_into() and recvfrom_into() fill a bytearray (or a
# memoryview of one). `select` waits for several sockets at once (and
# sys.stdin).
#
# Timeouts: settimeout(None) waits forever (Ctrl-C still stops it),
# settimeout(0) / setblocking(False) don't wait (OSError when nothing is
# there), settimeout(s) waits s seconds.

AF_INET = 2
AF_INET6 = 10
SOCK_STREAM = 1
SOCK_DGRAM = 2
SOCK_RAW = 3
IPPROTO_IP = 0
IPPROTO_TCP = 6
IPPROTO_UDP = 17
SOL_SOCKET = 1
SO_REUSEADDR = 4
SO_BROADCAST = 32
TCP_NODELAY = 1


def getaddrinfo(host, port, af=0, type=0, proto=0, flags=0):
    t = type if type else SOCK_STREAM
    return [(AF_INET, t, IPPROTO_UDP if t == SOCK_DGRAM else IPPROTO_TCP, '', (lan_resolve(host), port))]


def inet_ntoa(b):
    return '%d.%d.%d.%d' % (b[0], b[1], b[2], b[3])


def inet_aton(s):
    return bytes([int(x) for x in s.split('.')])


class socket:
    def __init__(self, af=AF_INET, type=SOCK_STREAM, proto=0):
        if af != AF_INET:
            raise OSError('only AF_INET')
        if type not in (SOCK_STREAM, SOCK_DGRAM):
            raise OSError('only SOCK_STREAM and SOCK_DGRAM')
        self._type = type
        self._sock = None
        self._port = 0
        self._timeout = None
        self._buf = b''
        self._closed = False
        self._listening = False

    def _ms(self):
        if self._timeout is None:
            return -1
        return int(self._timeout * 1000)

    def _udp(self):
        # A UDP socket is opened at its first use (or by bind)
        if self._sock is None:
            self._sock = lan_udp_open(self._port)
        return self._sock

    def settimeout(self, value):
        self._timeout = value

    def gettimeout(self):
        return self._timeout

    def setblocking(self, flag):
        self._timeout = None if flag else 0

    def setsockopt(self, level, optname, value):
        pass                        # SO_REUSEADDR and friends: nothing to do

    def bind(self, address):
        self._port = address[1]
        if self._type == SOCK_DGRAM:
            if self._sock is not None:
                lan_close(self._sock)
            self._sock = lan_udp_open(self._port)

    def listen(self, backlog=1):
        if self._type != SOCK_STREAM:
            raise OSError('listen() is for SOCK_STREAM')
        self._sock = lan_tcp_listen(self._port)
        self._listening = True

    def accept(self):
        if self._sock is None or self._sock < 0:
            raise OSError('not listening (all 5 sockets in use?)')
        conn, ip, port, listening = lan_tcp_accept(self._sock, self._ms(), self._port)
        self._sock = listening
        c = socket()
        c._sock = conn
        return c, (ip, port)

    def connect(self, address):
        if self._type == SOCK_DGRAM:
            self._peer = address    # send() then goes there
            return
        ms = self._ms()
        self._sock = lan_tcp_open(address[0], address[1], 5000 if ms < 0 else max(ms, 1))

    def send(self, data):
        if self._type == SOCK_DGRAM:
            return lan_udp_sendto(self._udp(), data, self._peer[0], self._peer[1])
        return lan_tcp_send(self._sock, data)

    def sendall(self, data):
        self.send(data)

    def write(self, data):
        return self.send(data)

    def sendto(self, data, address):
        return lan_udp_sendto(self._udp(), data, address[0], address[1])

    def recv(self, bufsize):
        if self._type == SOCK_DGRAM:
            return lan_udp_recvfrom(self._udp(), bufsize, self._ms())[0]
        if self._buf:
            data = self._buf[:bufsize]
            self._buf = self._buf[bufsize:]
            return data
        return lan_tcp_recv(self._sock, min(bufsize, 512), self._ms())

    def recvfrom(self, bufsize):
        data, ip, port = lan_udp_recvfrom(self._udp(), bufsize, self._ms())
        return data, (ip, port)

    def read(self, size=-1):
        if size >= 0:
            out = b''
            while len(out) < size:
                chunk = self.recv(size - len(out))
                if not chunk:
                    break
                out += chunk
            return out
        out = b''
        while True:
            chunk = self.recv(512)
            if not chunk:
                return out
            out += chunk

    def readline(self):
        line = b''
        while True:
            chunk = self.recv(512)
            if not chunk:
                return line
            i = chunk.find(b'\n')
            if i >= 0:
                self._buf = chunk[i + 1:] + self._buf
                return line + chunk[:i + 1]
            line += chunk

    def readinto(self, buf, nbytes=-1):
        # As read(): up to nbytes (len(buf)) bytes, fewer only at the end
        n = len(buf) if nbytes < 0 else min(nbytes, len(buf))
        data = self.read(n)
        buf[:len(data)] = data
        return len(data)

    def recv_into(self, buf, nbytes=0):
        # One recv() into buf: up to nbytes (len(buf)) bytes; how many came
        n = len(buf) if nbytes <= 0 else min(nbytes, len(buf))
        data = self.recv(n)
        buf[:len(data)] = data
        return len(data)

    def recvfrom_into(self, buf, nbytes=0):
        n = len(buf) if nbytes <= 0 else min(nbytes, len(buf))
        data, address = self.recvfrom(n)
        buf[:len(data)] = data
        return len(data), address

    def _ready(self):
        # For select: what it can do now (POLLIN 1, POLLOUT 4, POLLERR 8),
        # from the W5500's socket state and the bytes it holds
        if self._buf:
            return 5
        s = self._sock
        if s is None or s < 0:
            return 4 if self._type == SOCK_DGRAM else 0
        state = lan_sock_state(s)
        if self._listening:
            # (the listening socket itself becomes the connection)
            return 1 if state in (0x17, 0x1C) else (9 if state == 0 else 0)
        if state in (0x17, 0x22):           # established, UDP
            return 5 if lan_available(s) else 4
        if state == 0x1C:                   # the peer closed: the rest, then b''
            return 5
        return 9                            # closed: recv() says why

    def makefile(self, mode='rb', buffering=0):
        return self

    def fileno(self):
        return self._sock

    def close(self):
        if self._sock is not None and self._sock >= 0:
            lan_close(self._sock)
        self._sock = None
        self._closed = True

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()
