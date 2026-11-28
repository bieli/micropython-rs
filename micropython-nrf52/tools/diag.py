#!/usr/bin/env python3
"""Shows the firmware's flight recorder (src/diag.rs) from the bootloader's
CURRENT.UF2: short RST to GND twice, then

    python3 tools/diag.py [target/thumbv7em-none-eabihf/release/micropython-nrf52]

The page's address comes from the ELF's DIAG_PAGE symbol."""
import glob
import os
import struct
import sys


def symbol(elf, name):
    data = open(elf, "rb").read()
    shoff, = struct.unpack_from("<I", data, 0x20)
    shentsize, shnum = struct.unpack_from("<HH", data, 0x2E)
    heads = [struct.unpack_from("<10I", data, shoff + i * shentsize) for i in range(shnum)]
    for h in heads:
        if h[1] == 2:  # SHT_SYMTAB
            strtab = heads[h[6]]
            for off in range(h[4], h[4] + h[5], 16):
                st_name, value = struct.unpack_from("<II", data, off)
                end = data.index(b"\0", strtab[4] + st_name)
                if data[strtab[4] + st_name:end] == name:
                    return value
    sys.exit("diag.py: no %s in %s" % (name.decode(), elf))


def main():
    elf = sys.argv[1] if len(sys.argv) > 1 else "target/thumbv7em-none-eabihf/release/micropython-nrf52"
    page = symbol(elf, b"DIAG_PAGE")
    drives = [os.path.dirname(p) for p in glob.glob("/media/*/*/INFO_UF2.TXT") + glob.glob("/run/media/*/*/INFO_UF2.TXT")]
    if not drives:
        sys.exit("diag.py: no bootloader drive: short RST to GND twice quickly")
    data = open(os.path.join(drives[0], "CURRENT.UF2"), "rb").read()
    flash = {}
    for i in range(0, len(data), 512):
        addr, size = struct.unpack_from("<II", data, i + 12)
        flash[addr] = data[i + 32:i + 32 + size]
    text = b"".join(flash.get(page + k, b"\xff" * 256) for k in range(0, 4096, 256))
    text = text.split(b"\xff\xff\xff\xff")[0]
    print("flight recorder at %#x (%d bytes):" % (page, len(text)))
    print(text.decode("ascii", "replace").rstrip())


if __name__ == "__main__":
    main()
