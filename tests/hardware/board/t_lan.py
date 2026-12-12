# Ethernet (network.WIZNET5K, the W5500-EVB-Pico's W5500): link, DHCP, DNS,
# NTP, sockets, HTTP and HTTPS (TLS) requests, json, select; skipped on boards
# without it, or without a cable
import time
nic = None
try:
    import network
    nic = network.WIZNET5K()
except Exception as e:
    skip('lan', 'no network.WIZNET5K in this build (%s)' % type(e).__name__)
if nic is not None:
    try:
        check('WIZNET5K active(True)', nic.active(True) is True)
        mac = nic.config('mac')
        check('config("mac")', len(mac) == 6 and mac[0] & 2 == 2, ':'.join('%02x' % b for b in mac[:1]) + ':..')
        t0 = time.ticks_ms()
        linked = False
        while ms_since(t0) < 5000:
            if nic.link():
                linked = True
                break
            time.sleep_ms(100)
        if not linked:
            skip('lan link', 'no cable (or the other end is off)')
        else:
            check('link', nic.link() in (10, 100), '%d Mb/s' % nic.link())
            t0 = time.ticks_ms()
            nic.ifconfig('dhcp')
            ip = nic.ifconfig()
            check('ifconfig("dhcp")', nic.isconnected() and ip[0] != '0.0.0.0', '%s in %d ms' % (ip[0], ms_since(t0)))
            addr = lan_resolve('pool.ntp.org')
            check('DNS (pool.ntp.org)', addr.count('.') == 3, addr)
            import ntptime
            t = ntptime.time()
            check('NTP time', t > 848000000, str(time.gmtime(t)[:3]))
            import socket
            addr = socket.getaddrinfo('example.com', 80)[0][-1]
            s = socket.socket()
            s.settimeout(5)
            s.connect(addr)
            s.send(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
            status = s.readline()
            body = s.read()
            s.close()
            check('socket: TCP client (example.com:80)', status.find(b' 200 ') > 0 and body.find(b'Example') >= 0, '%d bytes' % len(body))
            # UDP may lose a datagram: up to 3 requests, and a failure here
            # doesn't stop the checks after it
            u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            u.settimeout(2)
            data, frm, tries = b'', ('', 0), 0
            while tries < 3 and not data:
                tries += 1
                try:
                    u.sendto(b'\x1b' + bytes(47), (lan_resolve('pool.ntp.org'), 123))
                    data, frm = u.recvfrom(64)
                except OSError:
                    pass
            u.close()
            check('socket: UDP sendto/recvfrom (NTP)', len(data) == 48 and frm[1] == 123,
                  '%s, try %d' % (frm[0], tries) if data else 'no reply in 3 tries')
            import urequests
            r = urequests.get('http://example.com/')
            check('HTTP GET (urequests)', r.status_code == 200 and 'Example' in r.text, '%d, %d bytes' % (r.status_code, len(r.content)))
            r.close()
            t0 = time.ticks_ms()
            r = urequests.get('https://example.com/', timeout=15)
            check('HTTPS GET (urequests, TLS 1.3)', r.status_code == 200 and 'Example' in r.text, '%d, %d bytes in %d ms' % (r.status_code, len(r.content), ms_since(t0)))
            import ssl
            s = socket.socket()
            s.settimeout(10)
            s.connect(socket.getaddrinfo('example.com', 443)[0][-1])
            s = ssl.wrap_socket(s, server_hostname='example.com')
            s.write(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
            status = s.readline()
            s.close()
            check('ssl.wrap_socket (example.com:443)', status.find(b' 200 ') > 0, status[:15])
            import json
            v = json.loads('{"a": [1, 2.5, null, true], "b": {"c": "x\\n\\u00e9"}}')
            check('json loads/dumps', v == {'a': [1, 2.5, None, True], 'b': {'c': 'x\n\u00e9'}} and json.dumps(v) == '{"a": [1, 2.5, null, true], "b": {"c": "x\\n\u00e9"}}', json.dumps(v['a']))
            # With all the modules above loaded: the build's function slots
            import select
            srv = socket.socket()
            srv.bind(('0.0.0.0', 8080))
            srv.listen(1)
            p = select.poll()
            p.register(srv, select.POLLIN)
            t0 = time.ticks_ms()
            ev = p.poll(200)
            dt = ms_since(t0)
            srv.close()
            check('select: poll() times out', ev == [] and 200 <= dt < 400, '%d ms' % dt)
            s = socket.socket()
            s.settimeout(5)
            s.connect(addr)
            r, w, x = select.select([s], [s], [], 2)
            check('select: connected is writable only', r == [] and len(w) == 1 and w[0] is s)
            s.send(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
            p = select.poll()
            p.register(s, select.POLLIN)
            ev = p.poll(5000)
            status = s.readline()
            s.close()
            check('select: poll() sees the reply', len(ev) == 1 and ev[0][1] & select.POLLIN and status.find(b' 200 ') > 0, status[:15])
    except Exception as e:
        done('lan', e)
