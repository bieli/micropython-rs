# urequests (also requests) on a PC: MicroPython's HTTP client, the RP2040
# port's API, over socket and ssl. HTTP/1.0; https:// through ssl, the
# server's certificate not checked (as MicroPython's urequests), so a board's
# script runs unchanged; redirects aren't followed (r.status_code 301, 302:
# r.headers['Location']).
#
#   import urequests
#   r = urequests.get('https://example.com/')
#   print(r.status_code, r.text)
#   r = urequests.post('http://host/api', json={'t': 21.5})
#   print(r.json())

import socket


class Response:
    def __init__(self, status_code, reason, headers, content):
        self.status_code = status_code
        self.reason = reason
        self.headers = headers
        self.content = content
        self.encoding = 'utf-8'
        # (decoded at once: binary content that isn't UTF-8 leaves text None)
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


def request(method, url, data=None, json=None, headers=None, timeout=5):
    tls, host, port, path, hostport = _split_url(url)
    if json is not None:
        import json as _json
        data = _json.dumps(json)
        if headers is None:
            headers = {}
        headers['Content-Type'] = 'application/json'
    if isinstance(data, str):
        data = data.encode()
    family, _, _, _, address = socket.getaddrinfo(host, port)[0]
    s = socket.socket(family)
    try:
        s.settimeout(timeout)
        s.connect(address)
        if tls:
            import ssl
            s = ssl.wrap_socket(s, server_hostname=host)
        head = '%s %s HTTP/1.0\r\nHost: %s\r\nUser-Agent: micropython-rs\r\nConnection: close\r\n' % (method, path, hostport)
        if headers:
            for k in headers:
                head += '%s: %s\r\n' % (k, headers[k])
        if data:
            head += 'Content-Length: %d\r\n' % len(data)
        s.write((head + '\r\n').encode())
        if data:
            s.write(data)
        raw = s.read()
    finally:
        s.close()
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


def patch(url, **kw):
    return request('PATCH', url, **kw)


def delete(url, **kw):
    return request('DELETE', url, **kw)


def head(url, **kw):
    return request('HEAD', url, **kw)
