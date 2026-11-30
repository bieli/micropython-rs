# ssl: MicroPython's ssl module on the W5500-EVB-Pico: TLS 1.3 client
# sockets on top of socket (the firmware does the cryptography, the W5500
# carries the bytes). One TLS connection at a time.
#
#   import socket, ssl
#   s = socket.socket()
#   s.connect(socket.getaddrinfo('example.com', 443)[0][-1])
#   s = ssl.wrap_socket(s, server_hostname='example.com')
#   s.write(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
#   print(s.read(200))
#   s.close()
#
# The server's certificate is NOT checked (CERT_NONE, MicroPython's default):
# the data is encrypted, but a machine in the middle could pose as the
# server. Asking for verification (CERT_REQUIRED) raises ValueError.

import socket as _socket

CERT_NONE = 0
CERT_OPTIONAL = 1
CERT_REQUIRED = 2
PROTOCOL_TLS_CLIENT = 16
PROTOCOL_TLS_SERVER = 17


class SSLSocket(_socket.socket):
    def __init__(self, sock, server_hostname=None):
        if sock._type != _socket.SOCK_STREAM or sock._sock is None:
            raise OSError('wrap a connected TCP socket')
        self._type = sock._type
        self._sock = sock._sock
        self._port = sock._port
        self._timeout = sock._timeout
        self._buf = b''
        self._closed = False
        ms = self._ms()
        lan_tls_wrap(self._sock, server_hostname or '', 10000 if ms < 0 else max(ms, 1))

    def send(self, data):
        return lan_tls_send(self._sock, data)

    def recv(self, bufsize):
        if self._buf:
            data = self._buf[:bufsize]
            self._buf = self._buf[bufsize:]
            return data
        return lan_tls_recv(self._sock, min(bufsize, 512), self._ms())


def _check(cert_reqs):
    if cert_reqs != CERT_NONE:
        raise ValueError('certificate verification is not supported (CERT_NONE only)')


def wrap_socket(sock, server_side=False, key=None, cert=None, cert_reqs=CERT_NONE,
                cadata=None, server_hostname=None, do_handshake=True):
    if server_side:
        raise ValueError('TLS servers are not supported')
    _check(cert_reqs)
    return SSLSocket(sock, server_hostname)


class SSLContext:
    def __init__(self, protocol=PROTOCOL_TLS_CLIENT):
        if protocol != PROTOCOL_TLS_CLIENT:
            raise ValueError('PROTOCOL_TLS_CLIENT only')
        self.verify_mode = CERT_NONE
        self.check_hostname = False

    def load_verify_locations(self, cafile=None, cadata=None):
        raise ValueError('certificate verification is not supported (CERT_NONE only)')

    def wrap_socket(self, sock, server_side=False, do_handshake_on_connect=True, server_hostname=None):
        if server_side:
            raise ValueError('TLS servers are not supported')
        _check(self.verify_mode)
        return SSLSocket(sock, server_hostname)
