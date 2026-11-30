# urequests: MicroPython's HTTP client (GET, POST, ...), over the W5500's TCP
# (the firmware's lan_tcp_* functions). http:// only (no TLS), HTTP/1.0.
#
#   import urequests
#   r = urequests.get('http://example.com/')
#   print(r.status_code, r.text)
#   r.close()


class Response:
    def __init__(self, status_code, reason, headers, content):
        self.status_code = status_code
        self.reason = reason
        self.headers = headers
        self.content = content
        self.encoding = 'utf-8'
        # (decoded at once: the interpreter has no `property`; binary
        # content that isn't UTF-8 leaves text None)
        try:
            self.text = content.decode('utf-8')
        except Exception:
            self.text = None

    def json(self):
        import json
        return json.loads(self.content)

    def close(self):
        pass


def _split_url(url):
    if url.startswith('https://'):
        raise ValueError('https is not supported (no TLS)')
    if not url.startswith('http://'):
        raise ValueError('only http:// URLs')
    rest = url[7:]
    slash = rest.find('/')
    if slash < 0:
        hostport, path = rest, '/'
    else:
        hostport, path = rest[:slash], rest[slash:]
    host, port = hostport, 80
    colon = hostport.find(':')
    if colon >= 0:
        host, port = hostport[:colon], int(hostport[colon + 1:])
    return host, port, path


def request(method, url, data=None, json=None, headers=None, timeout=5):
    host, port, path = _split_url(url)
    if json is not None:
        import json as _json
        data = _json.dumps(json)
        if headers is None:
            headers = {}
        headers['Content-Type'] = 'application/json'
    if isinstance(data, str):
        data = data.encode()
    ms = int(timeout * 1000)
    sock = lan_tcp_open(host, port, ms)
    try:
        head = '%s %s HTTP/1.0\r\nHost: %s\r\nUser-Agent: micropython-rs\r\nConnection: close\r\n' % (method, path, host)
        if headers:
            for k in headers:
                head += '%s: %s\r\n' % (k, headers[k])
        if data:
            head += 'Content-Length: %d\r\n' % len(data)
        lan_tcp_send(sock, head + '\r\n')
        if data:
            lan_tcp_send(sock, data)
        raw = b''
        while True:
            chunk = lan_tcp_recv(sock, 512, ms)
            if not chunk:
                break
            raw += chunk
    finally:
        lan_tcp_close(sock)
    end = raw.find(b'\r\n\r\n')
    if end < 0:
        raise OSError('no HTTP response')
    lines = raw[:end].decode().split('\r\n')
    parts = lines[0].split(' ', 2)
    status = int(parts[1])
    reason = parts[2] if len(parts) > 2 else ''
    resp_headers = {}
    for line in lines[1:]:
        colon = line.find(':')
        if colon > 0:
            resp_headers[line[:colon].strip()] = line[colon + 1:].strip()
    return Response(status, reason, resp_headers, raw[end + 4:])


def get(url, **kw):
    return request('GET', url, **kw)


def post(url, **kw):
    return request('POST', url, **kw)


def put(url, **kw):
    return request('PUT', url, **kw)


def delete(url, **kw):
    return request('DELETE', url, **kw)


def head(url, **kw):
    return request('HEAD', url, **kw)
