# can: CAN and CAN FD on the XIAO STM32C5's two FDCAN controllers
# (EXPERIMENTAL: untested on hardware), with MicroPython's pyb.CAN API:
#
#   from can import CAN
#   can = CAN(2, CAN.NORMAL, baudrate=500000)   # bus 2: the on-board transceiver
#   can.send(b'\x01\x02', 0x123)
#   print(can.recv(0, timeout=1000))            # (id, extframe, rtr, fmi, data)
#
#   CAN(1, ...)                                  # bus 1: D11 (RX) / D12 (TX), logic level
#   CAN(2, CAN.SILENT_LOOPBACK)                  # a self test inside the controller
#   CAN(2, baudrate=500000, data_baudrate=2000000)
#   can.send(bytes(64), 0x1ABCDE, extframe=True, fdf=True, brs=True)
#
# Modes as pyb.CAN's: NORMAL; LOOPBACK (the frames go out and come back);
# SILENT (listen only, no ACKs); SILENT_LOOPBACK (inside the controller:
# no bus, no transceiver). No filters yet: every frame is received
# (setfilter() raises NotImplementedError; clearfilter() does nothing).
# recv() raises OSError after the timeout; send() with timeout=0 queues
# the frame (3 at a time), with a timeout waits until it's sent (an
# OSError if no node ACKs it in time).

class CAN:
    NORMAL = 0
    LOOPBACK = 1
    SILENT = 2
    SILENT_LOOPBACK = 3

    STOPPED = 0
    ERROR_ACTIVE = 1
    ERROR_WARNING = 2
    ERROR_PASSIVE = 3
    BUS_OFF = 4

    def __init__(self, bus, mode=None, baudrate=500000, data_baudrate=0, **kw):
        if bus not in (1, 2):
            raise ValueError('CAN bus 1 or 2')
        self._bus = bus
        self._on = False
        if mode is not None:
            self.init(mode, baudrate=baudrate, data_baudrate=data_baudrate)

    def init(self, mode=0, baudrate=500000, data_baudrate=0, **kw):
        can_init(self._bus, mode, baudrate, data_baudrate)
        self._on = True

    def deinit(self):
        can_deinit(self._bus)
        self._on = False

    def send(self, data, id, timeout=0, rtr=False, extframe=False, fdf=False, brs=False):
        if isinstance(data, int):
            data = bytes([data & 0xFF])
        flags = (1 if extframe else 0) | (2 if rtr else 0) | (4 if fdf else 0) | (8 if brs else 0)
        can_send(self._bus, id, data, flags, timeout)

    def recv(self, fifo=0, list=None, timeout=5000):
        if fifo != 0:
            raise ValueError('FIFO 0 only (no filters route to FIFO 1 yet)')
        return can_recv(self._bus, timeout)

    def any(self, fifo=0):
        return fifo == 0 and can_any(self._bus) > 0

    def state(self):
        return can_state(self._bus)[0]

    def info(self, list=None):
        # pyb.CAN.info()'s 8 values: TEC, REC, warning, passive and bus-off
        # counts (0: not counted here), frames pending to send, frames
        # waiting in FIFO 0 and FIFO 1
        s = can_state(self._bus)
        return [s[1], s[2], 0, 0, 0, s[4], can_any(self._bus), 0]

    def setfilter(self, *args, **kw):
        raise NotImplementedError('CAN filters: not yet (every frame is received)')

    def clearfilter(self, *args, **kw):
        pass

    def __repr__(self):
        return 'CAN(%d)' % self._bus
