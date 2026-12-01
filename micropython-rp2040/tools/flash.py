#!/usr/bin/env python3
"""Flashes a UF2 file onto an RP2040 board (the W5500-EVB-Pico).

    python3 tools/flash.py target/micropython-rp2040.uf2

The board has to be in its boot ROM's BOOTSEL mode (USB 2e8a:0003); this
gets it there by the first way that works:

1. It's there already (BOOTSEL held while plugging in, or a picotool).
2. Our firmware's serial port (USB 2e8a:000a, "micropython-rs"): opened at
   1200 baud and closed (the "1200-baud touch"), which restarts it into
   BOOTSEL.
3. MicroPython's REPL (USB 2e8a:0005): Ctrl-C, then machine.bootloader().
4. Neither: hold BOOTSEL while plugging the board in.

Then `picotool load -x` writes the image and starts it (picotool from $PATH,
$PICOTOOL or ~/apps/picotool). No drive needs to be mounted."""
import glob
import os
import shutil
import subprocess
import sys
import termios
import time

BOOTSEL = ("2e8a", "0003")
OURS = ("2e8a", "000a")
MICROPYTHON = ("2e8a", "0005")


def usb_devices():
    """(vendor, product, product string, /dev/ttyACM* or None) of each USB device."""
    found = []
    for dev in glob.glob("/sys/bus/usb/devices/*"):
        try:
            ids = tuple(open(os.path.join(dev, f)).read().strip() for f in ("idVendor", "idProduct"))
        except OSError:
            continue
        try:
            product = open(os.path.join(dev, "product")).read().strip()
        except OSError:
            product = ""
        ttys = glob.glob(os.path.join(dev, "*", "tty", "ttyACM*"))
        found.append((ids[0], ids[1], product, "/dev/" + os.path.basename(ttys[0]) if ttys else None))
    return found


def find(ids):
    return [d for d in usb_devices() if d[:2] == ids]


def wait(ids, seconds):
    end = time.time() + seconds
    while time.time() < end:
        if find(ids):
            return True
        time.sleep(0.2)
    return False


def open_port(port):
    # udev grants access a moment after a new port appears: retry briefly
    for attempt in range(30):
        try:
            return os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        except PermissionError:
            if attempt == 29:
                raise
            time.sleep(0.1)


def touch_1200(port):
    """Opens `port`, sets 1200 baud, closes it: our firmware then restarts
    into BOOTSEL."""
    fd = open_port(port)
    try:
        attrs = termios.tcgetattr(fd)
        attrs[4] = attrs[5] = termios.B1200
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
    finally:
        os.close(fd)


def micropython_bootloader(port):
    """MicroPython's REPL: stop what runs, then machine.bootloader()."""
    fd = open_port(port)
    try:
        attrs = termios.tcgetattr(fd)
        attrs[4] = attrs[5] = termios.B115200
        attrs[3] &= ~(termios.ECHO | termios.ICANON)
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
        os.write(fd, b"\r\x03\x03")
        time.sleep(0.3)
        os.write(fd, b"import machine; machine.bootloader()\r")
        time.sleep(0.3)
    finally:
        os.close(fd)


def picotool():
    for path in (os.environ.get("PICOTOOL"), shutil.which("picotool"), os.path.expanduser("~/apps/picotool")):
        if path and os.access(path, os.X_OK):
            return path
    sys.exit("flash.py: picotool not found (put it on $PATH or set $PICOTOOL)")


def main():
    # --port /dev/ttyACMn: restart only that board (with several connected,
    # the first one found would be flashed)
    args = sys.argv[1:]
    port = None
    if "--port" in args:
        i = args.index("--port")
        port = args[i + 1]
        del args[i:i + 2]
    if len(args) != 1:
        sys.exit(__doc__)
    uf2 = args[0]
    tool = picotool()
    if port and find(BOOTSEL):
        sys.exit("flash.py: a board is in BOOTSEL already: it, not %s, would be written" % port)
    if not find(BOOTSEL):
        ours, mpy = find(OURS), find(MICROPYTHON)
        if port:
            ours = [d for d in ours if d[3] == port]
            mpy = [d for d in mpy if d[3] == port]
            if not ours and not mpy:
                sys.exit("flash.py: %s is no board of ours (or MicroPython's)" % port)
        if ours and ours[0][3]:
            print("flash.py: %s: restarting our firmware into BOOTSEL (1200-baud touch)" % ours[0][3])
            touch_1200(ours[0][3])
        elif mpy and mpy[0][3]:
            print("flash.py: %s: MicroPython: machine.bootloader()" % mpy[0][3])
            micropython_bootloader(mpy[0][3])
        if not wait(BOOTSEL, 10):
            sys.exit("flash.py: no board in BOOTSEL mode: hold BOOTSEL while plugging it in, then again")
    if len(find(BOOTSEL)) > 1:
        sys.exit("flash.py: more than one board in BOOTSEL: unplug the others")
    r = subprocess.run([tool, "load", "-x", uf2])
    if r.returncode != 0:
        sys.exit("flash.py: picotool load failed")
    print("flash.py: written and started")


if __name__ == "__main__":
    main()
