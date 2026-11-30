#!/usr/bin/env python3
"""TCP throughput of the W5500-EVB-Pico's Ethernet, against this PC.

    python3 micropython-rp2040/tools/lan_bench.py                # /dev/ttyACM0
    python3 micropython-rp2040/tools/lan_bench.py --port /dev/ttyACM1 --repeat 5
    python3 micropython-rp2040/tools/lan_bench.py --markdown     # a table for the docs
    python3 micropython-rp2040/tools/lan_bench.py --serve        # only the PC's side

The PC runs the other end (a TCP server on --tcp-port, 5050 by default) and
drives the board over its USB console (mpy.py's raw REPL): the board gets an
address by DHCP, connects to the PC and sends (TX) or receives (RX) a block
of data, four ways:

  native TX / RX   the firmware's lan_bench_send / lan_bench_recv: the W5500
                   path alone (SPI, the chip's TCP), no interpreter in the loop
  python TX / RX   socket.send of 2 KB / socket.recv(512) in a Python loop:
                   what a script gets

TX is timed by the PC (from the first byte to the last that arrives), RX by
the board (from the first byte to the last). Mb/s are 10^6 bits/s of TCP
payload. The PC's own speed doesn't count: a PC sends and receives at its
link's speed, 10-100x faster than the board.

A running main.py is stopped (Ctrl-C, then a soft reset in the raw REPL, which
doesn't start it again), the board's watchdog turned off (main.py may have
armed it; the bench runs longer than its timeout), and at the end the board is
reset, so its main.py starts again (--no-reset leaves it in the REPL).

--serve runs only the server, for a script of your own on the board: connect,
send b"TX <n>\\n" and then n bytes (the PC prints the rate), or b"RX <n>\\n"
and read n bytes.
"""

import argparse
import os
import socket
import statistics
import sys
import threading
import time

HERE = os.path.dirname(os.path.abspath(__file__))
sys.dont_write_bytecode = True  # no __pycache__ next to mpy.py
sys.path.insert(0, os.path.join(HERE, "..", "..", "micropython-esp32", "tools"))
from mpy import Board, error_summary  # noqa: E402

PATTERN = bytes((48 + i % 64) for i in range(65536))


class Server(threading.Thread):
    """Accepts one test per connection: a b"TX <n>\\n" or b"RX <n>\\n" line."""

    def __init__(self, port, verbose=False):
        super().__init__(daemon=True)
        self.sock = socket.socket()
        self.sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self.sock.bind(("0.0.0.0", port))
        self.sock.listen(4)
        self.verbose = verbose
        self.results = []  # (mode, bytes, seconds) as the PC timed them
        self.lock = threading.Lock()

    def run(self):
        while True:
            conn, peer = self.sock.accept()
            conn.settimeout(30)
            try:
                self.handle(conn, peer)
            except Exception as e:  # a test that failed on the board's side
                print(f"server: {peer[0]}: {type(e).__name__}: {e}", file=sys.stderr)
            finally:
                conn.close()

    def handle(self, conn, peer):
        head = b""
        while not head.endswith(b"\n"):
            b = conn.recv(1)
            if not b:
                return
            head += b
        mode, n = head.split()
        n = int(n)
        if mode == b"TX":  # the board sends n bytes
            got, t0 = 0, None
            while got < n:
                data = conn.recv(65536)
                if not data:
                    break
                if t0 is None:
                    t0 = time.perf_counter()
                got += len(data)
            seconds = time.perf_counter() - t0 if t0 else 0.0
        elif mode == b"RX":  # the board receives n bytes
            t0 = time.perf_counter()
            left = n
            while left > 0:
                k = min(left, len(PATTERN))
                conn.sendall(PATTERN[:k])
                left -= k
            conn.recv(1)  # the board closes when it has them all
            got, seconds = n, time.perf_counter() - t0
        else:
            return
        with self.lock:
            self.results.append((mode.decode(), got, seconds))
        if self.verbose:
            rate = got * 8 / seconds / 1e6 if seconds else 0
            print(f"server: {peer[0]} {mode.decode()} {got} bytes in {seconds * 1000:.0f} ms: {rate:.2f} Mb/s")


# ---- the board's side (each a short raw-REPL program; variables persist) ----

SETUP = """
import network, socket, time, machine
nic = network.WIZNET5K()
nic.active(True)
nic.ifconfig('dhcp')
print('@@ip', nic.ifconfig()[0], nic.link())
"""

CONNECT = """
s = socket.socket()
s.settimeout(15)
s.connect((PC, PORT))
s.send('%s %d\\n' % (MODE, N))
"""

TESTS = {
    "native TX": ("TX", """
us = lan_bench_send(s.fileno(), N)
s.close()
print('@@us', us)
"""),
    "native RX": ("RX", """
us = lan_bench_recv(s.fileno(), N, 15000)
s.close()
print('@@us', us)
"""),
    "python TX": ("TX", """
chunk = b'x' * 2048
left = N
t0 = time.ticks_us()
while left >= 2048:
    s.send(chunk)
    left -= 2048
if left:
    s.send(chunk[:left])
us = time.ticks_diff(time.ticks_us(), t0)
s.close()
print('@@us', us)
"""),
    "python RX": ("RX", """
got = 0
t0 = None
while got < N:
    d = s.recv(512)
    if not d:
        break
    if t0 is None:
        t0 = time.ticks_us()
    got += len(d)
us = time.ticks_diff(time.ticks_us(), t0)
s.close()
print('@@us', us, got)
"""),
}


def run(board, code):
    out, err = board.execute(code, stream=False)
    if err:
        raise RuntimeError(error_summary(err.decode("utf-8", "replace")))
    return out.decode("utf-8", "replace")


def field(out, key):
    for line in out.splitlines():
        if line.startswith("@@" + key + " "):
            return line.split()[1:]
    raise RuntimeError(f"no @@{key} in the board's output: {out!r}")


def local_ip_towards(ip):
    """This PC's address on the route to `ip` (no packet is sent)."""
    u = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    try:
        u.connect((ip, 9))
        return u.getsockname()[0]
    finally:
        u.close()


def mbps(nbytes, seconds):
    return nbytes * 8 / seconds / 1e6 if seconds > 0 else 0.0


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", default=os.environ.get("MPY_PORT", "/dev/ttyACM0"), help="the board's USB console")
    p.add_argument("--tcp-port", type=int, default=5050, help="the PC's server port (default 5050)")
    p.add_argument("--pc-ip", help="the PC's address as the board sees it (default: the route to the board)")
    p.add_argument("--native-bytes", type=int, default=4 << 20, help="bytes per native test (default 4 MiB)")
    p.add_argument("--python-bytes", type=int, default=1 << 20, help="bytes per Python test (default 1 MiB)")
    p.add_argument("--repeat", type=int, default=3, help="runs of each test (default 3; the median is reported)")
    p.add_argument("--only", help="comma-separated tests: native,python,tx,rx (default: all four)")
    p.add_argument("--markdown", action="store_true", help="print the results as a Markdown table")
    p.add_argument("--no-reset", action="store_true", help="leave the board in the REPL (no reset at the end)")
    p.add_argument("--serve", action="store_true", help="only run the PC's server (for your own board script)")
    args = p.parse_args()

    server = Server(args.tcp_port, verbose=args.serve)
    server.start()
    if args.serve:
        print(f"listening on port {args.tcp_port}; Ctrl-C ends")
        try:
            while True:
                time.sleep(1)
        except KeyboardInterrupt:
            return 0

    tests = list(TESTS)
    if args.only:
        want = set(args.only.split(","))
        tests = [t for t in tests if not ({"native", "python"} & want) or t.split()[0] in want]
        tests = [t for t in tests if not ({"tx", "rx"} & want) or t.split()[1].lower() in want]

    board = Board(args.port, 115200)
    board.enter_raw()
    # A soft reset in the raw REPL ends a main.py's session (its variables,
    # and the source text the REPL keeps for the session: the 16 KB arena
    # holds a 14 KB main.py) without running it again; its watchdog, if it
    # armed one, keeps running and goes off first thing
    board.soft_reset()
    run(board, "wdt_disable()")
    rows = []
    try:
        t0 = time.time()
        out = run(board, SETUP)
        ip, link = field(out, "ip")
        pc = args.pc_ip or local_ip_towards(ip)
        print(f"board {ip} ({link} Mb/s link, DHCP in {time.time() - t0:.1f} s) -> PC {pc}:{args.tcp_port}")
        run(board, f"PC = {pc!r}\nPORT = {args.tcp_port}\n")
        for name in tests:
            mode, body = TESTS[name]
            n = args.native_bytes if name.startswith("native") else args.python_bytes
            rates = []
            for _ in range(args.repeat):
                before = len(server.results)
                out = run(board, f"MODE = {mode!r}\nN = {n}\n" + CONNECT + body)
                us = int(field(out, "us")[0])
                time.sleep(0.2)  # the server's last bytes
                if mode == "TX":
                    pc_result = server.results[before:] if len(server.results) > before else []
                    if not pc_result or pc_result[-1][1] != n:
                        raise RuntimeError(f"{name}: the PC got {pc_result[-1][1] if pc_result else 0} of {n} bytes")
                    rates.append(mbps(n, pc_result[-1][2]))
                else:
                    rates.append(mbps(n, us / 1e6))
            med = statistics.median(rates)
            rows.append((name, n, med, max(rates), min(rates)))
            print(f"{name:10} {n:>9} bytes  {med:6.2f} Mb/s median ({min(rates):.2f}-{max(rates):.2f}, {args.repeat} runs)")
    finally:
        if not args.no_reset:
            try:
                board.serial.write(b"import machine; machine.reset()\r\x04")
            except Exception:
                pass
        else:
            board.exit_raw()

    if args.markdown:
        print()
        print("| Test | Bytes | Median Mb/s | Range Mb/s |")
        print("|---|---:|---:|---:|")
        for name, n, med, hi, lo in rows:
            print(f"| {name} | {n} | {med:.2f} | {lo:.2f}-{hi:.2f} |")
    return 0


if __name__ == "__main__":
    sys.exit(main())
