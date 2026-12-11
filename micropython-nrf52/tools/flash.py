#!/usr/bin/env python3
"""Flashes a UF2 file onto an nRF52840 board with the Adafruit bootloader.

    python3 tools/flash.py target/micropython-nrf52.uf2

1. The bootloader's USB drive (INFO_UF2.TXT naming an nRF52840) mounted
   under /media or /run/media: used as it is (present but not mounted, by
   its label NICENANO: mounted with udisksctl first).
2. Otherwise our firmware's serial port (USB 1209:0001, "micropython-rs"):
   opened at 1200 baud and closed (the "1200-baud touch"), which restarts
   the board into the bootloader; then the drive is awaited.
3. Neither: the board needs RST shorted to GND twice (no button).

The UF2 is copied onto the drive; the bootloader writes it and starts the
firmware, whose serial port is awaited (a few seconds)."""
import glob
import os
import shutil
import subprocess
import sys
import termios
import time

VID, PID = "1209", "0001"


def find_drive():
    for info in glob.glob("/media/*/*/INFO_UF2.TXT") + glob.glob("/run/media/*/*/INFO_UF2.TXT"):
        try:
            if "nRF52840" in open(info).read():
                return os.path.dirname(info)
        except OSError:
            pass
    mount_drive()
    return None


def mount_drive():
    """The bootloader's drive present but not mounted (the desktop doesn't
    always do it): mounted with udisksctl, as the user. Found by its label."""
    dev = "/dev/disk/by-label/NICENANO"
    if os.path.exists(dev):
        subprocess.run(["udisksctl", "mount", "--no-user-interaction", "-b", dev],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


def find_port():
    """Our firmware's /dev/ttyACM*, from its USB IDs in sysfs."""
    for tty in sorted(glob.glob("/sys/class/tty/ttyACM*")):
        usb = os.path.realpath(os.path.join(tty, "device", ".."))
        try:
            ids = [open(os.path.join(usb, f)).read().strip() for f in ("idVendor", "idProduct")]
        except OSError:
            continue
        try:
            product = open(os.path.join(usb, "product")).read()
        except OSError:
            # The name isn't always there (after the PC's suspend, say):
            # the IDs alone, then
            product = "micropython-rs"
        if ids == [VID, PID] and "micropython-rs" in product:
            return "/dev/" + os.path.basename(tty)
    return None


def touch_1200(port):
    """Opens `port`, sets 1200 baud, closes it (DTR drops): the firmware
    then resets into the bootloader."""
    # udev grants access a moment after a new port appears: retry briefly
    for attempt in range(30):
        try:
            fd = os.open(port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
            break
        except PermissionError:
            if attempt == 29:
                raise
            time.sleep(0.1)
    try:
        attrs = termios.tcgetattr(fd)
        attrs[4] = attrs[5] = termios.B1200
        attrs[2] |= termios.HUPCL
        termios.tcsetattr(fd, termios.TCSANOW, attrs)
        time.sleep(0.1)
    finally:
        os.close(fd)


def wait_for(find, seconds):
    end = time.time() + seconds
    while time.time() < end:
        found = find()
        if found:
            return found
        time.sleep(0.25)
    return None


def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    uf2 = sys.argv[1]
    drive = os.environ.get("DRIVE") or find_drive()
    if not drive:
        port = find_port()
        if not port:
            sys.exit("flash.py: no bootloader drive and no micropython-rs port: short RST to GND twice "
                     "quickly (the board has no button), then run make flash again")
        print("flash.py: %s -> the bootloader (1200-baud touch)" % port)
        touch_1200(port)
        drive = wait_for(find_drive, 20)
        if not drive:
            sys.exit("flash.py: the bootloader's drive didn't appear (is it mounted automatically?)")
    print("flash.py: %s -> %s" % (uf2, drive))
    shutil.copyfile(uf2, os.path.join(drive, os.path.basename(uf2)))
    try:
        os.sync()
    except OSError:
        pass  # the bootloader restarts as soon as it has the last block
    # The port, once udev has given access to it (a moment after it appears)
    port = wait_for(lambda: (lambda p: p if p and os.access(p, os.R_OK | os.W_OK) else None)(find_port()), 15)
    print("flash.py: the firmware is running on %s" % port if port else
          "flash.py: copied; no micropython-rs port yet (the firmware may not have started)")


if __name__ == "__main__":
    main()
