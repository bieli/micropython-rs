# socket (usocket): MicroPython's socket module over Wi-Fi (FEATURES=wifi),
# on the firmware's wifi_tcp_* / wifi_udp_* functions. TCP clients and
# servers, UDP; 8 sockets at once (a server counts once). Connect a WLAN
# first (network.WLAN), or start the access point for a server on it.
#
#   import socket
#   addr = socket.getaddrinfo('example.com', 80)[0][-1]
#   s = socket.socket()
#   s.connect(addr)
#   s.write(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
#   print(s.read())
#   s.close()
#
#   srv = socket.socket()              # a server: on the station's address
#   srv.bind(('0.0.0.0', 80))          # and the access point's (192.168.4.1),
#   srv.listen(2)                      # whichever is on; up to 2 connections
#   conn, addr = srv.accept()          # waiting on each (default 1)
#
# Memory: each socket takes about 3 KB of the radio heap, and the Wi-Fi
# driver keeps 10 KB of it for its frames: a few sockets at once (MemoryError
# beyond). Close the ones done with.
#
# Timeouts: settimeout(None) waits forever (Ctrl-C still stops it),
# settimeout(0) / setblocking(False) don't wait: recv() raises OSError(11),
# read()/readline()/readinto() give None when nothing is there;
# settimeout(s) waits s seconds (then OSError). `select` waits for several
# sockets at once (and sys.stdin). No IPv6, no TLS (https) here.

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
    return [(AF_INET, t, IPPROTO_UDP if t == SOCK_DGRAM else IPPROTO_TCP, '', (wifi_resolve(host), port))]


def inet_ntoa(b):
    return '%d.%d.%d.%d' % (b[0], b[1], b[2], b[3])


def inet_aton(s):
    return bytes([int(x) for x in s.split('.')])


class socket:
    def __init__(self, af=AF_INET, type=SOCK_STREAM, proto=0):
        if af != AF_INET:
            raise OSError('only AF_INET')
        if type != SOCK_STREAM and type != SOCK_DGRAM:
            raise OSError('only SOCK_STREAM and SOCK_DGRAM')
        self._type = type
        self._s = -1                # the firmware's socket number
        self._port = 0
        self._t = -1                # the timeout in ms: -1 forever, 0 none
        self._peer = None

    def settimeout(self, value):
        self._t = -1 if value is None else int(value * 1000)

    def gettimeout(self):
        return None if self._t < 0 else self._t / 1000

    def setblocking(self, flag):
        self._t = -1 if flag else 0

    def setsockopt(self, level, optname, value):
        pass                        # SO_REUSEADDR and friends: nothing to do

    def _udp(self):
        # A UDP socket is opened at its first use (or by bind)
        if self._s < 0:
            self._s = wifi_udp_open(self._port)
        return self._s

    def bind(self, address):
        self._port = address[1]
        if self._type == SOCK_DGRAM:
            self.close()
            self._udp()

    def listen(self, backlog=1):
        if self._type != SOCK_STREAM:
            raise OSError('listen() is for SOCK_STREAM')
        self._s = wifi_tcp_listen(self._port, backlog)

    def accept(self):
        conn, ip, port = wifi_tcp_accept(self._s, self._t)
        c = socket()
        c._s = conn
        return c, (ip, port)

    def connect(self, address):
        if self._type == SOCK_DGRAM:
            self._peer = address    # send() then goes there
            return
        s = wifi_tcp_open(address[0], address[1], self._t)
        if s < 0:
            raise OSError(-s)       # ECONNREFUSED 111, ETIMEDOUT 110, EHOSTUNREACH 113
        self._s = s

    def send(self, data):
        if self._type == SOCK_DGRAM:
            return self.sendto(data, self._peer)
        return wifi_tcp_send(self._s, data, self._t, 0)

    def sendall(self, data):
        # (write(): the same, as MicroPython's stream write)
        if self._type == SOCK_DGRAM:
            return self.sendto(data, self._peer)
        return wifi_tcp_send(self._s, data, self._t, 1)

    write = sendall

    def sendto(self, data, address):
        return wifi_udp_sendto(self._udp(), data, address[0], address[1], self._t)

    def recv(self, bufsize):
        if self._type == SOCK_DGRAM:
            return wifi_udp_recvfrom(self._udp(), bufsize, self._t)[0]
        if self._t == 0 and not wifi_sock_ready(self._s) & 1:
            raise OSError(11)       # EAGAIN: nothing yet
        return wifi_tcp_recv(self._s, bufsize, self._t, 0)

    def recvfrom(self, bufsize):
        data, ip, port = wifi_udp_recvfrom(self._udp(), bufsize, self._t)
        return data, (ip, port)

    def read(self, size=-1):
        # size bytes (fewer at the end), or all until the peer closes;
        # non-blocking: what is there (None: nothing)
        out = b''
        while size < 0 or len(out) < size:
            if self._t == 0 and not wifi_sock_ready(self._s) & 1:
                return out if out else None
            chunk = wifi_tcp_recv(self._s, 512 if size < 0 else min(size - len(out), 512), self._t, 0)
            if not chunk:
                break
            out += chunk
        return out

    def readline(self):
        line = b''
        while True:
            if self._t == 0 and not wifi_sock_ready(self._s) & 1:
                return line if line else None
            chunk = wifi_tcp_recv(self._s, 512, self._t, 1)
            line += chunk
            if not chunk or chunk[-1] == 10:
                return line

    def readinto(self, buf, nbytes=-1):
        # As read(): up to nbytes (len(buf)) bytes, fewer only at the end
        n = len(buf) if nbytes < 0 else min(nbytes, len(buf))
        data = self.read(n)
        if data is None:
            return None
        buf[:len(data)] = data
        return len(data)

    def recv_into(self, buf, nbytes=0):
        # One recv() into buf: up to nbytes (len(buf)) bytes; how many came
        n = len(buf) if nbytes <= 0 else min(nbytes, len(buf))
        data = self.recv(n)
        buf[:len(data)] = data
        return len(data)

    def _ready(self):
        # For select: POLLIN 1, POLLOUT 4, POLLERR 8
        if self._s < 0:
            return 4 if self._type == SOCK_DGRAM else 0
        return wifi_sock_ready(self._s)

    def makefile(self, mode='rb', buffering=0):
        return self

    def fileno(self):
        return self._s

    def close(self):
        if self._s >= 0:
            wifi_sock_close(self._s)
        self._s = -1

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()
