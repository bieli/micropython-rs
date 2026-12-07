#!/usr/bin/env bash
# machine.Pin and machine.I2C through Linux's real interfaces, against the
# kernel's simulated hardware: gpio-sim (a GPIO chip whose inputs are pulled
# from sysfs, its outputs read there) and i2c-stub (an SMBus chip at 0x50,
# 256 registers). The setup needs root (sudo: CI's runner); the scripts run
# as the user, as a Raspberry Pi's would.
#
#   micropython-pc/tests/linux_devices.sh path/to/mpy-cli
set -euo pipefail
bin=$(realpath "$1")
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# The modules: in linux-modules-extra on Ubuntu's runners
if ! sudo modprobe gpio-sim 2>/dev/null; then
    sudo apt-get install -y -qq "linux-modules-extra-$(uname -r)" > /dev/null
    sudo modprobe gpio-sim
fi
sudo modprobe i2c-dev 2>/dev/null || true
sudo modprobe i2c-stub chip_addr=0x50

# A chip of 8 lines: 0 named "led", 3 named "button"
mountpoint -q /sys/kernel/config || sudo mount -t configfs none /sys/kernel/config
cfg=/sys/kernel/config/gpio-sim/mpy
sudo mkdir -p "$cfg/bank0/line0" "$cfg/bank0/line3"
echo 8 | sudo tee "$cfg/bank0/num_lines" > /dev/null
echo led | sudo tee "$cfg/bank0/line0/name" > /dev/null
echo button | sudo tee "$cfg/bank0/line3/name" > /dev/null
echo 1 | sudo tee "$cfg/live" > /dev/null
chip=$(cat "$cfg/bank0/chip_name")
sim=/sys/devices/platform/$(cat "$cfg/dev_name")/$chip
sudo chmod a+rw "/dev/$chip"
echo "gpio-sim: /dev/$chip"

failed=0
check() {
    # check NAME EXPECTED ACTUAL
    if [ "$2" != "$3" ]; then
        echo "::error::$1: expected"
        echo "$2"
        echo "::error::got"
        echo "$3"
        failed=1
    else
        echo "$1: ok"
    fi
}

cat > "$work/gpio.py" << 'EOF'
from machine import Pin
import sys, time
led = Pin('led', Pin.OUT, value=1)
print('led', led.value())
led.off()
print('led', led.value())
led.toggle()
print('led', led.value())
button = Pin('button', Pin.IN)
print('button', button.value())
edges = []
button.irq(lambda p: edges.append(p.value()))
print('ready')
time.sleep(3)           # the shell pulls the button up, then down
print('edges', edges)
# The same line by chip:line, pulled up by the script
again = Pin(sys.argv[1] + ':3', Pin.IN, Pin.PULL_UP)
print('pulled up', again.value())
try:
    button.on()
except OSError as e:
    print('input on', e.errno)
EOF

"$bin" --no-window "$work/gpio.py" "$chip" > "$work/gpio.out" 2>&1 &
pid=$!
for _ in $(seq 100); do grep -q ready "$work/gpio.out" && break; sleep 0.05; done
led=$(cat "$sim/sim_gpio0/value")
echo pull-up | sudo tee "$sim/sim_gpio3/pull" > /dev/null
sleep 0.5
echo pull-down | sudo tee "$sim/sim_gpio3/pull" > /dev/null
wait $pid || true
check "the led's level, seen by the kernel" 1 "$led"
check gpio.py "led 1
led 0
led 1
button 0
ready
edges [1, 0]
pulled up 1
input on 1" "$(cat "$work/gpio.out")"

bus=
for d in /sys/bus/i2c/devices/i2c-*; do
    grep -q "SMBus stub" "$d/name" && bus=${d##*-}
done
sudo chmod a+rw "/dev/i2c-$bus"
echo "i2c-stub: /dev/i2c-$bus"

cat > "$work/i2c.py" << 'EOF'
from machine import I2C
import sys
i2c = I2C(int(sys.argv[1]))
print('scan', i2c.scan())
i2c.writeto_mem(0x50, 0x10, b'\x12\x34\x56')
print(i2c.readfrom_mem(0x50, 0x10, 3))
print(i2c.readfrom_mem(0x50, 0x11, 1))
print(i2c.writeto(0x50, b'\x20\x99'))       # register 0x20 = 0x99
print(i2c.readfrom_mem(0x50, 0x20, 1))
i2c.writeto(0x50, b'\x10')                  # the chip's pointer: 0x10
print(i2c.readfrom(0x50, 1))
try:
    i2c.readfrom_mem(0x51, 0, 1)
except OSError as e:
    print('0x51', e.errno)
try:
    i2c.readfrom(0x50, 4)
except OSError as e:
    print(e)
EOF
"$bin" "$work/i2c.py" "$bus" > "$work/i2c.out" 2>&1 || true
check i2c.py "scan [80]
b'\x124V'
b'4'
2
b'\x99'
b'\x12'
0x51 19
[Errno 95] EOPNOTSUPP: /dev/i2c-$bus is an SMBus adapter: reads one byte at a time (readfrom_mem reads more)" "$(cat "$work/i2c.out")"

exit $failed
