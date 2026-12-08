# select (uselect): which sockets (and sys.stdin) can be read or written
# now, or the wait until one can. MicroPython's poll objects, and CPython's
# select():
#
#   import select, socket
#   p = select.poll()
#   p.register(server, select.POLLIN)       # a connection to accept
#   p.register(conn, select.POLLIN)         # data to read
#   for sock, event in p.poll(1000):        # at most 1 s ([] after it)
#       ...
#   r, w, x = select.select([server, conn], [], [], 1.0)
#   p.register(sys.stdin, select.POLLIN)    # a key pressed (a board's
#   if p.poll(0): c = sys.stdin.read(1)     # console; not on a PC yet)
#
# Sockets and sys.stdin: what has a _ready() (what it can do now: POLLIN 1,
# POLLOUT 4, POLLERR 8). A wait looks every 5 ms (Ctrl-C stops it).
# POLLOUT is there once a socket is connected (the OS takes what is sent);
# a closed connection is POLLIN (its recv() gives b''). ipoll() is poll().

import time

POLLIN = 1
POLLOUT = 4
POLLERR = 8
POLLHUP = 16


class poll:
    def __init__(self):
        self._entries = []          # [socket, eventmask]

    def _find(self, obj):
        for e in self._entries:
            if e[0] is obj:
                return e
        return None

    def register(self, obj, eventmask=POLLIN | POLLOUT):
        if not hasattr(obj, '_ready'):
            raise TypeError('select: sockets and sys.stdin only')
        e = self._find(obj)
        if e:
            e[1] = eventmask
        else:
            self._entries.append([obj, eventmask])

    def modify(self, obj, eventmask):
        e = self._find(obj)
        if not e:
            raise OSError(2, 'ENOENT')
        e[1] = eventmask

    def unregister(self, obj):
        self._entries = [e for e in self._entries if e[0] is not obj]

    def poll(self, timeout=-1):
        # timeout in ms: -1 (or None) waits for ever, 0 doesn't wait
        if timeout is None:
            timeout = -1
        start = time.ticks_ms()
        while True:
            found = []
            for obj, mask in self._entries:
                events = obj._ready() & (mask | POLLERR | POLLHUP)
                if events:
                    found.append((obj, events))
            if found or timeout == 0:
                return found
            if timeout > 0 and time.ticks_diff(time.ticks_ms(), start) >= timeout:
                return found
            time.sleep_ms(5)

    def ipoll(self, timeout=-1, flags=0):
        return self.poll(timeout)


def _among(obj, objs):
    for o in objs:
        if o is obj:
            return True
    return False


def select(rlist, wlist, xlist, timeout=None):
    # timeout in seconds (None: for ever); three lists of the ready ones
    p = poll()
    for obj in rlist:
        p.register(obj, POLLIN)
    for obj in wlist:
        e = p._find(obj)
        p.register(obj, (e[1] if e else 0) | POLLOUT)
    for obj in xlist:
        if not p._find(obj):
            p.register(obj, 0)
    found = p.poll(-1 if timeout is None else int(timeout * 1000))
    r = [o for o, ev in found if ev & (POLLIN | POLLERR | POLLHUP) and _among(o, rlist)]
    w = [o for o, ev in found if ev & POLLOUT and _among(o, wlist)]
    x = [o for o, ev in found if ev & POLLERR and _among(o, xlist)]
    return r, w, x
