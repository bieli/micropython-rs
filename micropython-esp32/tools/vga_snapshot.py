#!/usr/bin/env python3
"""A screenshot of the board's VGA framebuffer as a PNG (no monitor needed):

    python3 tools/vga_snapshot.py shot.png [--port /dev/ttyACM0] [--scale 2]

Reads `vga.row(y)` for every row through tools/mpy.py's raw REPL (RGB222
bytes, 2 bits per channel) and writes an RGB PNG with the standard library
only. --scale 2 doubles each pixel, as the monitor shows it (640x480).
The board must run a build with the `vga` module and be drawing already."""
import argparse
import os
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))


def board_rows(port):
    script = ("import vga\n"
              "for y in range(vga.HEIGHT):\n"
              "    print('R', y, vga.row(y).hex())\n")
    out = subprocess.run([sys.executable, os.path.join(HERE, "mpy.py"), "--no-check", "--port", port, "exec", script],
                         capture_output=True, text=True, timeout=600).stdout
    rows = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[0] == "R":
            rows[int(parts[1])] = bytes.fromhex(parts[2])
    if not rows:
        sys.exit("vga_snapshot.py: no rows from the board:\n" + out[-500:])
    return [rows[y] for y in sorted(rows)]


def png(path, rows, scale):
    level = [0, 85, 170, 255]
    raw = bytearray()
    for row in rows:
        line = bytearray()
        for b in row:
            line += bytes([level[b & 3], level[b >> 2 & 3], level[b >> 4 & 3]]) * scale
        for _ in range(scale):
            raw += b"\0" + line
    width, height = len(rows[0]) * scale, len(rows) * scale

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)))
        f.write(chunk(b"IDAT", zlib.compress(bytes(raw), 9)))
        f.write(chunk(b"IEND", b""))
    print("%s: %dx%d" % (path, width, height))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("png")
    p.add_argument("--port", default=os.environ.get("MPY_PORT", "/dev/ttyACM0"))
    p.add_argument("--scale", type=int, default=1)
    a = p.parse_args()
    png(a.png, board_rows(a.port), a.scale)


if __name__ == "__main__":
    main()
