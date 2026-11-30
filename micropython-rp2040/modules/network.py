# network: MicroPython's network module on the W5500-EVB-Pico (its rp2
# port's WIZNET5K class), in Python on top of the firmware's lan_* functions.
#
#   import network
#   nic = network.WIZNET5K()      # the board's W5500 (SPI0, GP16-21)
#   nic.active(True)
#   nic.ifconfig('dhcp')          # or ('192.168.1.50', '255.255.255.0', '192.168.1.1', '8.8.8.8')
#   print(nic.isconnected(), nic.ifconfig(), nic.config('mac'))
#
# The W5500 does TCP and UDP itself: urequests and ntptime use it.

STAT_IDLE = 0
STAT_GOT_IP = 3

_hostname = 'micropython-rs'


def hostname(name=None):
    global _hostname
    if name is None:
        return _hostname
    _hostname = name


class WIZNET5K:
    # MicroPython's signature takes the SPI bus and the pins: on this board
    # they're fixed (SPI0, CS GP17, RST GP20), so they're accepted and ignored
    def __init__(self, spi=None, pin_cs=None, pin_rst=None):
        pass

    def active(self, is_active=None):
        if is_active is None:
            return bool(lan_active())
        return bool(lan_active(1 if is_active else 0))

    def isconnected(self):
        # A link and an address
        return lan_active() and lan_link() != 0 and lan_ifconfig()[0] != '0.0.0.0'

    def status(self, param=None):
        if param is not None:
            raise ValueError('unknown status param')
        return STAT_GOT_IP if self.isconnected() else STAT_IDLE

    def ifconfig(self, config=None):
        if config is None:
            return lan_ifconfig()
        if config == 'dhcp':
            if not lan_active():
                lan_active(1)
            lan_dhcp()
            return
        lan_set_ifconfig(config[0], config[1], config[2], config[3])

    def ipconfig(self, *args, **kwargs):
        # The newer API: ipconfig(dhcp4=True), ipconfig('addr4')
        if kwargs.get('dhcp4'):
            self.ifconfig('dhcp')
            return
        if args and args[0] == 'addr4':
            c = lan_ifconfig()
            return (c[0], c[1])
        raise ValueError('unknown ipconfig param')

    def config(self, *args, **kwargs):
        if kwargs:
            if 'hostname' in kwargs:
                hostname(kwargs['hostname'])
            return
        if len(args) != 1:
            raise TypeError('config() takes one parameter name')
        if args[0] == 'mac':
            return lan_mac()
        if args[0] in ('hostname', 'dhcp_hostname'):
            return hostname()
        raise ValueError('unknown config param')

    def link(self):
        # The cable's speed in Mb/s (10 or 100), 0 without a link
        return lan_link()
