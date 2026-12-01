#!/usr/bin/env python3
"""Flashes the Black Pill (STM32F411CEU6) through ST's ROM bootloader (DFU).

    python3 tools/flash.py target/micropython-stm32f411.bin
    python3 tools/flash.py --backup FILE     # only read the flash into FILE

The board has to be in its ROM bootloader (USB 0483:df11, "STM32 BOOTLOADER");
this gets it there by the first way that works:

1. It's there already (BOOT0 held while pressing and releasing NRST).
2. Our firmware's serial port (USB 0483:5740, "micropython-rs"): opened at
   1200 baud and closed (the "1200-baud touch"), which restarts it into DFU.
3. MicroPython's REPL (USB f055:9800): Ctrl-C, then machine.bootloader().
4. None: hold BOOT0, press and release NRST, release BOOT0.

Then `dfu-util -a 0 -s 0x08000000:leave -D` writes the image (erasing the
sectors it covers) and starts it. --backup FILE reads the whole 512 KB flash
into FILE instead, and writes nothing (dfu-util -U; a board with read
protection refuses); the board is left in DFU (reset it to run its
firmware)."""
import glob
import os
import subprocess
import sys
import termios
import time

DFU = ("0483", "df11")
OURS = ("0483", "5740")
MICROPYTHON = ("f055", "9800")
FLASH = "0x08000000"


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
    into ST's ROM bootloader."""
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


def dfu_util(*args):
    cmd = ["dfu-util", "-d", "0483:df11", "-a", "0", *args]
    print("flash.py: " + " ".join(cmd))
    return subprocess.run(cmd).returncode


def to_dfu():
    if find(DFU):
        return True
    # 0483:5740 is ST's generic CDC ID (CubeMX projects, Blue Pills): only
    # the port whose product string is ours gets the touch
    ours = [d for d in find(OURS) if d[3] and d[2].startswith("micropython-rs")]
    mp = [d for d in find(MICROPYTHON) if d[3]]
    if ours:
        print("flash.py: %s: restarting our firmware into DFU (1200-baud touch)" % ours[0][3])
        touch_1200(ours[0][3])
    elif mp:
        print("flash.py: %s: MicroPython: machine.bootloader()" % mp[0][3])
        micropython_bootloader(mp[0][3])
    return wait(DFU, 10)


def main():
    args = sys.argv[1:]
    backup = None
    if "--backup" in args:
        i = args.index("--backup")
        backup = args[i + 1]
        del args[i:i + 2]
    if len(args) != (0 if backup else 1):
        sys.exit(__doc__)
    if not to_dfu():
        sys.exit("flash.py: no board in DFU mode: hold BOOT0, press and release NRST, release BOOT0; then again")
    if backup:
        if os.path.exists(backup):
            sys.exit("flash.py: %s exists already (not overwritten)" % backup)
        if dfu_util("-s", FLASH + ":524288", "-U", backup) != 0 or os.path.getsize(backup) != 524288:
            sys.exit("flash.py: the backup failed (read protection?)")
        print("flash.py: backup: %s (512 KB); the board stays in DFU (press NRST)" % backup)
        return
    if dfu_util("-s", FLASH + ":leave", "-D", args[0]) not in (0, 74):
        # (dfu-util 0.9 exits 74 after :leave when the board has gone: it started)
        sys.exit("flash.py: dfu-util failed")
    print("flash.py: written and started")


if __name__ == "__main__":
    main()
