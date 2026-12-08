# ssl (also ussl, tls) on a PC: MicroPython's ssl module, TLS 1.2 and 1.3
# client sockets over socket (the PC's rustls, micropython-pc/src/tls.rs).
#
#   import socket, ssl
#   s = socket.socket()
#   s.connect(socket.getaddrinfo('example.com', 443)[0][-1])
#   s = ssl.wrap_socket(s, server_hostname='example.com')
#   s.write(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
#   print(s.read(200))
#   s.close()
#
# As MicroPython's (and the RP2040 port's), the server's certificate is NOT
# checked by default (CERT_NONE): the data is encrypted, but a machine in the
# middle could pose as the server. cert_reqs=CERT_REQUIRED checks it: it must
# chain to Mozilla's root certificates (built in), or to cadata's (DER or PEM
# bytes), and name server_hostname. The TLS socket is the socket's: send,
# recv, read, readline, readinto, settimeout, select work as on it.

import socket as _socket
import _net

CERT_NONE = 0
CERT_OPTIONAL = 1
CERT_REQUIRED = 2
PROTOCOL_TLS_CLIENT = 16
PROTOCOL_TLS_SERVER = 17


class SSLSocket(_socket.socket):
    def __init__(self, sock, server_hostname=None, verify=False, cadata=b''):
        if sock._type != _socket.SOCK_STREAM or not sock._h:
            raise OSError(107, 'wrap a connected TCP socket')
        self._af = sock._af
        self._type = sock._type
        self._h = sock._h
        self._timeout = sock._timeout
        self._buf = b''
        self._bound = None
        self._peer = None
        self._broadcast = False
        sock._h = 0                 # (the connection is this socket's now)
        ms = self._ms()
        # (a non-blocking socket's handshake waits up to 10 s)
        _socket._ok(_net.tls_wrap(self._h, server_hostname or '', 1 if verify else 0,
                                  cadata, 10000 if ms == 0 else ms))

    def getpeercert(self, binary_form=False):
        # The server's certificate, DER (as MicroPython: binary_form=True)
        if not binary_form:
            raise ValueError('getpeercert(True) only')
        return _socket._ok(_net.tls_peercert(self._h))


def _cadata(cadata):
    if cadata is None:
        return b''
    return cadata.encode() if isinstance(cadata, str) else bytes(cadata)


def wrap_socket(sock, server_side=False, key=None, cert=None, cert_reqs=CERT_NONE,
                cadata=None, server_hostname=None, do_handshake=True):
    if server_side:
        raise ValueError('TLS servers are not supported')
    return SSLSocket(sock, server_hostname, cert_reqs == CERT_REQUIRED, _cadata(cadata))


class SSLContext:
    def __init__(self, protocol=PROTOCOL_TLS_CLIENT):
        if protocol != PROTOCOL_TLS_CLIENT:
            raise ValueError('PROTOCOL_TLS_CLIENT only')
        self.verify_mode = CERT_NONE
        self.check_hostname = False
        self._cadata = b''

    def load_verify_locations(self, cafile=None, cadata=None):
        # Certificates to check servers' against (instead of Mozilla's)
        if cafile is not None:
            with open(cafile, 'rb') as f:
                self._cadata += f.read()
        self._cadata += _cadata(cadata)

    def load_default_certs(self, purpose=None):
        pass

    def wrap_socket(self, sock, server_side=False, do_handshake_on_connect=True,
                    server_hostname=None):
        if server_side:
            raise ValueError('TLS servers are not supported')
        return SSLSocket(sock, server_hostname, self.verify_mode == CERT_REQUIRED,
                         self._cadata)
