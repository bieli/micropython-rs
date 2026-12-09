# urequests (also requests) on a PC: MicroPython's HTTP client (the API of
# micropython-lib's requests, which the RP2040 port has too), over socket
# and ssl. HTTP/1.0; https:// through ssl, the server's certificate not
# checked (as MicroPython's), so a board's script runs unchanged.
#
#   import urequests
#   r = urequests.get('https://example.com/')
#   print(r.status_code, r.text)
#   r = urequests.post('http://host/api', json={'t': 21.5}, auth=('me', 'pw'))
#   print(r.json())
#   r = urequests.get(url, stream=True)    # the body not read yet: r.raw
#   first = r.raw.read(1024)               # is the socket
#   r.close()
#
# Redirects (301, 302, 303: then a GET; 307, 308: the same request) are
# followed, up to 10 (allow_redirects=False: the 3xx response itself, its
# r.headers['Location']); a chunked body (Transfer-Encoding: chunked) is
# put back together. Response: status_code, reason, headers, url, ok,
# content (bytes), text, json(), raw, close().

import socket

_REDIRECTS = 10


class Response:
    def __init__(self, raw, status_code, reason, headers, url, chunked):
        self.raw = raw
        self.status_code = status_code
        self.reason = reason
        self.headers = headers
        self.url = url
        self.ok = status_code < 400
        self.encoding = 'utf-8'
        self._chunked = chunked
        self._content = None

    def close(self):
        if self.raw:
            self.raw.close()
            self.raw = None

    @property
    def content(self):
        # read once, the first time (stream=False reads it at once)
        if self._content is None:
            try:
                if self._chunked:
                    self._content = _unchunk(self.raw)
                else:
                    self._content = self.raw.read()
            finally:
                self.close()
        return self._content

    @property
    def text(self):
        return self.content.decode(self.encoding)

    def json(self):
        import json
        return json.loads(self.content)


def _unchunk(s):
    # Transfer-Encoding: chunked: hex size line, data, CRLF; size 0 ends
    out = b''
    while True:
        line = s.readline()
        if not line:
            raise OSError('chunked body cut short')
        size = int(line.decode().split(';')[0].strip(), 16)
        if size == 0:
            break
        data = s.read(size)
        if len(data) < size:
            raise OSError('chunked body cut short')
        out += data
        s.readline()
    return out


def _split_url(url):
    if url.startswith('https://'):
        tls, rest, port = True, url[8:], 443
    elif url.startswith('http://'):
        tls, rest, port = False, url[7:], 80
    else:
        raise ValueError('only http:// and https:// URLs')
    slash = rest.find('/')
    if slash < 0:
        hostport, path = rest, '/'
    else:
        hostport, path = rest[:slash], rest[slash:]
    host = hostport
    if hostport.startswith('['):
        # an IPv6 address: [::1]:8080
        end = hostport.find(']')
        host = hostport[1:end]
        if hostport[end + 1:end + 2] == ':':
            port = int(hostport[end + 2:])
    else:
        colon = hostport.find(':')
        if colon >= 0:
            host, port = hostport[:colon], int(hostport[colon + 1:])
    return tls, host, port, path, hostport


def _join(url, location):
    # a Location relative to url: //host/p, /p or p
    if location.startswith('http://') or location.startswith('https://'):
        return location
    scheme = url[:url.find('//')]
    if location.startswith('//'):
        return scheme + location
    tls, host, port, path, hostport = _split_url(url)
    base = scheme + '//' + hostport
    if location.startswith('/'):
        return base + location
    path = path.split('?')[0]
    return base + path[:path.rfind('/') + 1] + location


def _has(headers, name):
    name = name.lower()
    for k in headers:
        if k.lower() == name:
            return True
    return False


def _send(method, url, data, headers, timeout):
    # one request: the response with its head read, the body not yet
    tls, host, port, path, hostport = _split_url(url)
    family, _, _, _, address = socket.getaddrinfo(host, port)[0]
    s = socket.socket(family)
    try:
        s.settimeout(timeout)
        s.connect(address)
        if tls:
            import ssl
            s = ssl.wrap_socket(s, server_hostname=host)
        head = '%s %s HTTP/1.0\r\n' % (method, path)
        if not _has(headers, 'Host'):
            head += 'Host: %s\r\n' % hostport
        if not _has(headers, 'User-Agent'):
            head += 'User-Agent: micropython-rs\r\n'
        head += 'Connection: close\r\n'
        for k in headers:
            head += '%s: %s\r\n' % (k, headers[k])
        if data:
            head += 'Content-Length: %d\r\n' % len(data)
        s.write((head + '\r\n').encode())
        if data:
            s.write(data)
        line = s.readline()
        parts = line.decode().strip().split(' ', 2)
        if len(parts) < 2 or not parts[0].startswith('HTTP/'):
            raise OSError('no HTTP response')
        status = int(parts[1])
        reason = parts[2] if len(parts) > 2 else ''
        resp_headers = {}
        chunked = False
        while True:
            line = s.readline()
            if not line or line == b'\r\n' or line == b'\n':
                break
            line = line.decode().strip()
            colon = line.find(':')
            if colon > 0:
                k, v = line[:colon].strip(), line[colon + 1:].strip()
                resp_headers[k] = v
                if k.lower() == 'transfer-encoding' and 'chunked' in v.lower():
                    chunked = True
    except BaseException:
        s.close()
        raise
    return Response(s, status, reason, resp_headers, url, chunked)


def request(method, url, data=None, json=None, headers=None, stream=None,
            auth=None, **options):
    # (timeout=5, allow_redirects=True: in options, a function having at most
    # 8 parameters here)
    timeout = options.pop('timeout', 5)
    allow_redirects = options.pop('allow_redirects', True)
    for k in options:
        raise TypeError("unexpected keyword argument '%s'" % k)
    headers = dict(headers) if headers else {}
    if json is not None:
        import json as _json
        data = _json.dumps(json)
        if not _has(headers, 'Content-Type'):
            headers['Content-Type'] = 'application/json'
    if isinstance(data, str):
        data = data.encode()
    if auth is not None:
        import binascii
        user, password = auth
        token = binascii.b2a_base64(('%s:%s' % (user, password)).encode())
        headers['Authorization'] = 'Basic ' + token.decode().strip()
    for _ in range(_REDIRECTS + 1):
        r = _send(method, url, data, headers, timeout)
        location = None
        for k in r.headers:
            if k.lower() == 'location':
                location = r.headers[k]
        if not allow_redirects or location is None or \
                r.status_code not in (301, 302, 303, 307, 308):
            if not stream:
                r.content
            return r
        r.close()
        new = _join(url, location)
        if _split_url(new)[4] != _split_url(url)[4]:
            # another server: the credentials stay here
            for k in list(headers):
                if k.lower() == 'authorization':
                    del headers[k]
        url = new
        if r.status_code in (301, 302, 303) and method != 'HEAD':
            method, data = 'GET', None
            for k in list(headers):
                if k.lower() == 'content-type':
                    del headers[k]
    raise OSError('too many redirects')


def get(url, **kw):
    return request('GET', url, **kw)


def post(url, **kw):
    return request('POST', url, **kw)


def put(url, **kw):
    return request('PUT', url, **kw)


def patch(url, **kw):
    return request('PATCH', url, **kw)


def delete(url, **kw):
    return request('DELETE', url, **kw)


def head(url, **kw):
    return request('HEAD', url, **kw)
