# Ethernet (network.WIZNET5K, the W5500-EVB-Pico's W5500): link, DHCP, DNS,
# NTP and an HTTP request; skipped on boards without it, or without a cable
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
            u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
            u.settimeout(2)
            u.sendto(b'\x1b' + bytes(47), (lan_resolve('pool.ntp.org'), 123))
            data, frm = u.recvfrom(64)
            u.close()
            check('socket: UDP sendto/recvfrom (NTP)', len(data) == 48 and frm[1] == 123, frm[0])
            import urequests
            r = urequests.get('http://example.com/')
            check('HTTP GET (urequests)', r.status_code == 200 and 'Example' in r.text, '%d, %d bytes' % (r.status_code, len(r.content)))
            r.close()
    except Exception as e:
        done('lan', e)
