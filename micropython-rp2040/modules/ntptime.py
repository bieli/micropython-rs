# ntptime: MicroPython's ntptime module over the W5500 (network.WIZNET5K).
#
#   import ntptime
#   ntptime.host = 'pool.ntp.org'   # the default; a name or an IP address
#   ntptime.settime()               # sets the board's clock (UTC); OSError on failure
#
# Needs an address (nic.ifconfig('dhcp')); the name is looked up with the
# DNS server DHCP gave. time() is in seconds since 2000-01-01 UTC. A lost
# packet is asked for again: 3 tries of `timeout` seconds each.

host = 'pool.ntp.org'
timeout = 1


def time():
    return lan_ntp(host, int(timeout * 1000)) // 1000000


def settime():
    us = lan_ntp(host, int(timeout * 1000))
    rtc_set(us // 1000000, us % 1000000)
