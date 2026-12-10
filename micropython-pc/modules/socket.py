# socket (usocket) on a PC: MicroPython's socket module over the PC's
# network (see micropython-pc/src/net.rs), with the boards' API, so their
# network scripts run unchanged. TCP clients and servers, UDP; IPv4 and IPv6.
#
#   import socket
#   addr = socket.getaddrinfo('example.com', 80)[0][-1]
#   s = socket.socket()
#   s.connect(addr)
#   s.send(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
#   print(s.recv(512))
#   s.close()
#
#   srv = socket.socket()              # a server
#   srv.bind(('0.0.0.0', 8080))
#   srv.listen(1)
#   conn, addr = srv.accept()
#
# An address may name a host ('example.com', 80), as in CPython.
# Timeouts: settimeout(None) waits for ever (Ctrl-C still stops it),
# settimeout(0) / setblocking(False) don't wait (recv(): OSError EAGAIN when
# nothing is there; read(), readinto(): None), settimeout(s) waits s seconds (then OSError ETIMEDOUT).
# Errors are OSError with MicroPython's errno numbers (Linux's) on every OS.
# readinto(), recv_into() and recvfrom_into() fill a bytearray (or a
# memoryview of one). `select` waits for several sockets at once. (No ssl yet.)

import _net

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


def _ok(r):
    # A network function's result, or its error raised: -errno
    if isinstance(r, int) and r < 0:
        raise OSError(-r, _net.error(-r))
    return r


def getaddrinfo(host, port, af=0, type=0, proto=0, flags=0):
    found = _net.getaddrinfo(host, port)
    if isinstance(found, int):
        raise OSError(-2, _net.error(-found))
    t = type if type else SOCK_STREAM
    p = IPPROTO_UDP if t == SOCK_DGRAM else IPPROTO_TCP
    return [(f, t, p, '', (ip, n)) for f, ip, n in found if not af or f == af]


def inet_ntoa(b):
    return '%d.%d.%d.%d' % (b[0], b[1], b[2], b[3])


def inet_aton(s):
    return bytes([int(x) for x in s.split('.')])


class socket:
    def __init__(self, af=AF_INET, type=SOCK_STREAM, proto=0):
        if af not in (AF_INET, AF_INET6):
            raise OSError(97, 'only AF_INET and AF_INET6')
        if type not in (SOCK_STREAM, SOCK_DGRAM):
            raise OSError(22, 'only SOCK_STREAM and SOCK_DGRAM')
        self._af = af
        self._type = type
        self._h = 0
        self._timeout = None
        self._buf = b''
        self._bound = None
        self._peer = None
        self._broadcast = False

    def _ms(self):
        if self._timeout is None:
            return -1
        return int(self._timeout * 1000)

    def _any(self):
        return '::' if self._af == AF_INET6 else '0.0.0.0'

    def _udp(self):
        # A UDP socket is made at its first use (or by bind)
        if not self._h:
            self._h = _ok(_net.udp_bind(self._any(), 0))
            if self._broadcast:
                _ok(_net.broadcast(self._h, 1))
        return self._h

    def settimeout(self, value):
        self._timeout = value

    def gettimeout(self):
        return self._timeout

    def setblocking(self, flag):
        self._timeout = None if flag else 0

    def setsockopt(self, level, optname, value):
        # SO_BROADCAST counts; SO_REUSEADDR is the OS's way already (a
        # server's port is free again at once)
        if optname == SO_BROADCAST:
            self._broadcast = bool(value)
            if self._h and self._type == SOCK_DGRAM:
                _ok(_net.broadcast(self._h, 1 if value else 0))

    def bind(self, address):
        if self._type == SOCK_DGRAM:
            if self._h:
                _net.close(self._h)
            self._h = _ok(_net.udp_bind(address[0], address[1]))
            if self._broadcast:
                _ok(_net.broadcast(self._h, 1))
        else:
            self._bound = address

    def listen(self, backlog=5):
        if self._type != SOCK_STREAM:
            raise OSError(95, 'listen() is for SOCK_STREAM')
        host, port = self._bound if self._bound else (self._any(), 0)
        self._h = _ok(_net.tcp_listen(host, port, backlog))

    def accept(self):
        h, ip, port = _ok(_net.accept(self._h, self._ms()))
        c = socket(self._af, SOCK_STREAM)
        c._h = h
        return c, (ip, port)

    def connect(self, address):
        if self._type == SOCK_DGRAM:
            self._peer = address    # send() then goes there
            return
        self._h = _ok(_net.tcp_connect(address[0], address[1], self._ms()))

    def getsockname(self):
        return _ok(_net.name(self._udp() if self._type == SOCK_DGRAM else self._h))

    def send(self, data):
        if self._type == SOCK_DGRAM:
            return self.sendto(data, self._peer)
        return _ok(_net.send(self._h, data))

    def sendall(self, data):
        self.send(data)

    def write(self, data):
        return self.send(data)

    def sendto(self, data, address):
        return _ok(_net.sendto(self._udp(), data, address[0], address[1]))

    def recv(self, bufsize):
        if self._buf:
            data = self._buf[:bufsize]
            self._buf = self._buf[bufsize:]
            return data
        h = self._udp() if self._type == SOCK_DGRAM else self._h
        return _ok(_net.recv(h, bufsize, self._ms()))

    def recvfrom(self, bufsize):
        data, ip, port = _ok(_net.recvfrom(self._udp(), bufsize, self._ms()))
        return data, (ip, port)

    def read(self, size=-1):
        # non-blocking: what is there, None when nothing (MicroPython's
        # stream read; recv() raises EAGAIN)
        out = b''
        while size < 0 or len(out) < size:
            try:
                chunk = self.recv(4096 if size < 0 else size - len(out))
            except OSError as e:
                if e.errno != 11 or self._timeout != 0:
                    raise
                return out if out else None
            if not chunk:
                break
            out += chunk
        return out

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

    def recvfrom_into(self, buf, nbytes=0):
        n = len(buf) if nbytes <= 0 else min(nbytes, len(buf))
        data, address = self.recvfrom(n)
        buf[:len(data)] = data
        return len(data), address

    def _ready(self):
        # For select: what it can do now (POLLIN 1, POLLOUT 4, POLLERR 8)
        if self._buf:
            return 5                    # (readline() kept the rest)
        if not self._h:
            return 4 if self._type == SOCK_DGRAM else 0
        return _ok(_net.ready(self._h))

    def makefile(self, mode='rb', buffering=0):
        return self

    def fileno(self):
        return self._h

    def close(self):
        if self._h:
            _net.close(self._h)
        self._h = 0

    def __enter__(self):
        return self

    def __exit__(self, *args):
        self.close()
