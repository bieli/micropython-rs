#!/usr/bin/env python3
"""Checks and measures the Modbus TCP device of scripts/modbus_device.py.

    python3 micropython-rp2040/tools/modbus_test.py 192.168.0.122            # check, then measure
    python3 micropython-rp2040/tools/modbus_test.py 192.168.0.122 --check    # the protocol only
    python3 micropython-rp2040/tools/modbus_test.py 192.168.0.122 --bench --clients 5 --seconds 5 --markdown

Only Python's standard library. The check compares the device with a model of
it over random reads and writes (every function, any range), then the
exceptions, split and joined requests, broken frames, and several clients at
once. The bench gives requests per second, the time to an answer, and how
many bytes of register data go over.

It WRITES registers and coils (it puts them back at the end). So it asks for
the device's identification first and stops unless that says micropython-rs:
never run it against a real PLC. --read-only-bench measures reads only, with
no such question, and writes nothing.
"""

import argparse
import random
import socket
import statistics
import struct
import sys
import threading
import time

BITS = 2000
REGS = 4000
CLIENTS = 5


class ModbusError(Exception):
    pass


class Client:
    def __init__(self, host, port, timeout=5.0, unit=1):
        self.sock = socket.create_connection((host, port), timeout)
        self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        self.unit = unit
        self.tid = random.randrange(65536)

    def close(self):
        self.sock.close()

    def exactly(self, n):
        data = b""
        while len(data) < n:
            part = self.sock.recv(n - len(data))
            if not part:
                raise ConnectionError("the device closed the connection")
            data += part
        return data

    def frame(self, pdu):
        self.tid = (self.tid + 1) & 0xFFFF
        return struct.pack(">HHHB", self.tid, 0, len(pdu) + 1, self.unit) + pdu

    def answer(self, tid=None):
        t, proto, size, unit = struct.unpack(">HHHB", self.exactly(7))
        if t != (self.tid if tid is None else tid) or proto or unit != self.unit or not 2 < size <= 254:
            raise ModbusError(f"wrong header: transaction {t}, protocol {proto}, length {size}, unit {unit}")
        return self.exactly(size - 1)

    def ask(self, pdu):
        self.sock.sendall(self.frame(pdu))
        return self.answer()

    def call(self, pdu):
        """The answer's data; ModbusError for an exception."""
        r = self.ask(pdu)
        if r[0] == pdu[0] | 0x80:
            raise ModbusError(f"function {pdu[0]}: exception {r[1]}")
        if r[0] != pdu[0]:
            raise ModbusError(f"function {pdu[0]}: answered as {r[0]}")
        return r[1:]

    def registers(self, fc, a, n):
        r = self.call(struct.pack(">BHH", fc, a, n))
        if r[0] != 2 * n or len(r) != 1 + 2 * n:
            raise ModbusError("wrong byte count")
        return list(struct.unpack(f">{n}H", r[1:]))

    def bits(self, fc, a, n):
        r = self.call(struct.pack(">BHH", fc, a, n))
        if r[0] != (n + 7) // 8 or len(r) != 1 + r[0]:
            raise ModbusError("wrong byte count")
        if n % 8 and r[-1] >> (n % 8):
            raise ModbusError("unused bits are not 0")
        return [r[1 + i // 8] >> (i % 8) & 1 for i in range(n)]

    def write_registers(self, a, values):
        n = len(values)
        r = self.call(struct.pack(f">BHHB{n}H", 16, a, n, 2 * n, *values))
        if r != struct.pack(">HH", a, n):
            raise ModbusError("wrong echo")

    def write_bits(self, a, values):
        n = len(values)
        r = self.call(struct.pack(">BHHB", 15, a, n, (n + 7) // 8) + pack_bits(values))
        if r != struct.pack(">HH", a, n):
            raise ModbusError("wrong echo")


def pack_bits(values):
    out = bytearray((len(values) + 7) // 8)
    for i, v in enumerate(values):
        out[i // 8] |= v << (i % 8)
    return bytes(out)


def identify(c):
    r = c.call(bytes([43, 14, 1, 0]))
    if r[0] != 14:
        raise ModbusError("no device identification")
    out, i = [], 6
    for _ in range(r[5]):
        out.append(r[i + 2 : i + 2 + r[i + 1]].decode("ascii", "replace"))
        i += 2 + r[i + 1]
    return out


class Checks:
    def __init__(self):
        self.passed = self.failed = 0

    def __call__(self, name, ok, detail=""):
        self.passed += bool(ok)
        self.failed += not ok
        print(f"  {'ok  ' if ok else 'FAIL'} {name}{('  (' + str(detail) + ')') if detail != '' and not ok else ''}")


def read_all(c):
    """The coils and the holding registers, whole."""
    regs, bits = [], []
    for a in range(0, REGS, 125):
        regs += c.registers(3, a, 125)
    bits += c.bits(1, 0, BITS)
    return regs, bits


def random_ops(c, rng, count, regs, bits):
    """Random reads and writes against the model (regs, bits from 100 on:
    the ones below move the simulated plant). The first difference, or None."""
    for k in range(count):
        op = rng.choice((1, 3, 5, 6, 15, 16, 22, 23))
        most = {1: 2000, 3: 125, 15: 1968, 16: 123, 23: 121}.get(op, 1)
        n = rng.choice((1, rng.randint(1, min(20, most)), rng.randint(1, most), most))
        table = BITS if op in (1, 5, 15) else REGS
        low = 0 if op in (1, 3) else 100
        n = min(n, table - low)
        a = rng.choice((low, table - n, rng.randint(low, table - n)))
        where = f"operation {k}: function {op}, address {a}, count {n}"
        if op == 1:
            if c.bits(1, a, n) != bits[a : a + n]:
                return where
        elif op == 3:
            if c.registers(3, a, n) != regs[a : a + n]:
                return where
        elif op == 5:
            v = rng.getrandbits(1)
            p = struct.pack(">BHH", 5, a, 0xFF00 * v)
            if c.call(p) != p[1:]:
                return where
            bits[a] = v
        elif op == 6:
            v = rng.getrandbits(16)
            p = struct.pack(">BHH", 6, a, v)
            if c.call(p) != p[1:]:
                return where
            regs[a] = v
        elif op == 15:
            v = [rng.getrandbits(1) for _ in range(n)]
            c.write_bits(a, v)
            bits[a : a + n] = v
        elif op == 16:
            v = [rng.getrandbits(16) for _ in range(n)]
            c.write_registers(a, v)
            regs[a : a + n] = v
        elif op == 22:
            am, om = rng.getrandbits(16), rng.getrandbits(16)
            p = struct.pack(">BHHH", 22, a, am, om)
            if c.call(p) != p[1:]:
                return where
            regs[a] = regs[a] & am | om & ~am & 0xFFFF
        else:
            v = [rng.getrandbits(16) for _ in range(n)]
            rn = rng.randint(1, 125)
            ra = rng.randint(0, REGS - rn)
            regs[a : a + n] = v  # the write comes before the read
            r = c.call(struct.pack(f">BHHHHB{n}H", 23, ra, rn, a, n, 2 * n, *v))
            if r != struct.pack(f">B{rn}H", 2 * rn, *regs[ra : ra + rn]):
                return where
    r, b = read_all(c)
    if r != regs or b != bits:
        return "the tables at the end"
    return None


def check(host, port, count, seed):
    t = Checks()
    c = Client(host, port)
    saved = read_all(c)
    rng = random.Random(seed)
    try:
        diff = random_ops(c, rng, count, list(saved[0]), list(saved[1]))
        t(f"{count} random reads and writes agree with the model", diff is None, diff)

        t("input registers 100-3999 hold their address",
          all(c.registers(4, a, 100) == list(range(a, a + 100)) for a in range(100, REGS, 100)))
        c.call(struct.pack(">BHH", 5, 5, 0xFF00))
        time.sleep(0.3)
        t("coils 0-15 are read back as inputs 16-31", c.bits(2, 16, 16) == c.bits(1, 0, 16) and c.bits(2, 21, 1) == [1])
        up = struct.unpack(">I", struct.pack(">2H", *c.registers(4, 0, 2)))[0]
        time.sleep(2.1)
        up2 = struct.unpack(">I", struct.pack(">2H", *c.registers(4, 0, 2)))[0]
        t("the uptime counts seconds", up2 - up in (2, 3), (up, up2))
        chip, tank = c.registers(4, 2, 2)
        t("the temperatures are believable", 0 < chip < 900 and 440 < tank < 760, (chip, tank))
        c.call(struct.pack(">BHH", 6, 0, 1200))
        c.call(struct.pack(">BHH", 5, 1, 0xFF00))
        time.sleep(1.8)
        t("the motor reaches its set speed", c.registers(4, 6, 1) == [1200] and c.bits(2, 0, 2) == [1, 1],
          (c.registers(4, 6, 1), c.bits(2, 0, 2)))

        def exception(name, pdu, code):
            r = c.ask(pdu)
            t(f"{name}: exception {code}", r == bytes([pdu[0] | 0x80, code]), r.hex())

        for fc in (7, 8, 11, 17, 20, 24, 100):
            exception(f"function {fc}", bytes([fc, 0, 0, 0, 0]), 1)
        exception("read past the registers", struct.pack(">BHH", 3, 3999, 2), 2)
        exception("read at address 65535", struct.pack(">BHH", 4, 65535, 1), 2)
        exception("read past the coils", struct.pack(">BHH", 1, 1999, 2), 2)
        exception("write past the registers", struct.pack(">BHHB2H", 16, 3999, 2, 4, 1, 2), 2)
        exception("write past the coils", struct.pack(">BHHBB", 15, 1999, 2, 1, 3), 2)
        exception("write one outside", struct.pack(">BHH", 6, 4000, 1), 2)
        exception("0 registers", struct.pack(">BHH", 3, 0, 0), 3)
        exception("126 registers", struct.pack(">BHH", 3, 0, 126), 3)
        exception("2001 coils", struct.pack(">BHH", 1, 0, 2001), 3)
        exception("a coil value of 1", struct.pack(">BHH", 5, 200, 1), 3)
        exception("a wrong byte count", struct.pack(">BHHB2H", 16, 200, 2, 3, 1, 2), 3)
        exception("a short request", b"\x03\x00\x00", 3)
        exception("a long request", struct.pack(">BHHB", 3, 0, 1, 9), 3)
        t("an object's identification", c.call(bytes([43, 14, 4, 1]))[8:] == b"W5500-EVB-Pico")
        exception("an unknown object", bytes([43, 14, 4, 9]), 2)

        # Framing: TCP is a stream, requests may come in pieces or together
        f = c.frame(struct.pack(">BHH", 4, 100, 3))
        for b in f:
            c.sock.sendall(bytes([b]))
            time.sleep(0.005)
        t("a request sent byte by byte", c.answer() == b"\x04\x06" + struct.pack(">3H", 100, 101, 102))
        frames = [(c.frame(struct.pack(">BHH", 4, 100 + i, 60)), c.tid, i) for i in range(20)]
        c.sock.sendall(b"".join(x[0] for x in frames))
        t("20 requests in one piece, answered in order",
          all(c.answer(tid) == b"\x04\x78" + struct.pack(">60H", *range(100 + i, 160 + i)) for _, tid, i in frames))
        for unit in (0, 1, 17, 255):
            c.unit = unit
            c.registers(3, 0, 1)
        t("any unit number, sent back", True)
        c.unit = 1

        def closes(name, raw):
            x = Client(host, port)
            try:
                x.sock.sendall(raw)
                x.sock.settimeout(3)
                got = x.sock.recv(100)
                t(name + ": disconnected", got == b"", got.hex())
            except ConnectionError:
                t(name + ": disconnected", True)
            except socket.timeout:
                t(name + ": disconnected", False, "still connected")
            finally:
                x.close()

        closes("a wrong protocol number", bytes.fromhex("000100010006010300000001"))
        closes("a length over 254", bytes.fromhex("0001000001000103000000010000"))
        closes("an HTTP request", b"GET / HTTP/1.0\r\n\r\n")

        for _ in range(15):
            x = Client(host, port)
            x.registers(3, 0, 1)
            x.close()
        t("15 clients one after another", True)
        time.sleep(0.3)
        more = [Client(host, port) for _ in range(CLIENTS - 1)]
        t(f"{CLIENTS} clients at once",
          all(x.registers(4, 100 + i, 2) == [100 + i, 101 + i] for i, x in enumerate(more + [c])))
        try:
            extra = Client(host, port, 3)
            extra.registers(3, 0, 1)
            t("one more is refused", False)
        except (OSError, ModbusError):
            t("one more is refused", True)
        t("the others still work", all(x.registers(3, 0, 1) for x in more + [c]))
        for x in more:
            x.close()
        time.sleep(0.5)
        x = Client(host, port)
        t("a new one after they left", x.registers(4, 500, 1) == [500])
        x.close()
    finally:
        try:
            put_back(c, saved)
        except (OSError, ModbusError) as e:
            print(f"  the registers were not put back: {e}")
        c.close()
    return t


def put_back(c, saved):
    regs, bits = saved
    for a in range(0, REGS, 100):
        c.write_registers(a, regs[a : a + 100])
    for a in range(0, BITS, 1000):
        c.write_bits(a, bits[a : a + 1000])


def measure(host, port, pdus, seconds, clients):
    """(requests per second, the times to an answer in ms): each client asks
    the pdus in turn, the next once the last is answered, as a SCADA does."""
    times, errors = [], []
    lock = threading.Lock()
    conns = [Client(host, port) for _ in range(clients)]
    begin = threading.Barrier(clients + 1)

    def work(c):
        mine = []
        try:
            for p in pdus:
                c.call(p)
            begin.wait()
            end = time.perf_counter() + seconds
            k = 0
            while time.perf_counter() < end:
                t0 = time.perf_counter()
                c.call(pdus[k % len(pdus)])
                mine.append((time.perf_counter() - t0) * 1000)
                k += 1
        except Exception as e:
            errors.append(e)
            begin.abort()
        with lock:
            times.extend(mine)

    threads = [threading.Thread(target=work, args=(c,)) for c in conns]
    for t in threads:
        t.start()
    try:
        begin.wait()
    except threading.BrokenBarrierError:
        pass
    t0 = time.perf_counter()
    for t in threads:
        t.join()
    took = time.perf_counter() - t0
    for c in conns:
        c.close()
    if errors:
        raise errors[0]
    return len(times) / took, times


def bench(host, port, seconds, clients, markdown, reads_only):
    regs = lambda n: struct.pack(f">{n}H", *(i * 7 & 0xFFFF for i in range(n)))  # noqa: E731
    # (name, requests, bytes of data each carries)
    tests = [
        ("read 1 holding register (3)", [struct.pack(">BHH", 3, 200, 1)], 2),
        ("read 10 holding registers (3)", [struct.pack(">BHH", 3, 200, 10)], 20),
        ("read 125 holding registers (3)", [struct.pack(">BHH", 3, 200, 125)], 250),
        ("read 125 input registers (4)", [struct.pack(">BHH", 4, 200, 125)], 250),
        ("read 16 discrete inputs (2)", [struct.pack(">BHH", 2, 0, 16)], 2),
        ("read 2000 coils (1)", [struct.pack(">BHH", 1, 0, 2000)], 250),
        ("write 1 register (6)", [struct.pack(">BHH", 6, 300, 1234)], 2),
        ("write 1 coil (5)", [struct.pack(">BHH", 5, 300, 0xFF00), struct.pack(">BHH", 5, 300, 0)], 1),
        ("write 10 registers (16)", [struct.pack(">BHHB", 16, 300, 10, 20) + regs(10)], 20),
        ("write 123 registers (16)", [struct.pack(">BHHB", 16, 300, 123, 246) + regs(123)], 246),
        ("write 1968 coils (15)", [struct.pack(">BHHB", 15, 32, 1968 - 32, 242) + bytes(242)], 242),
        ("write 121, read 125 (23)", [struct.pack(">BHHHHB", 23, 500, 125, 300, 121, 242) + regs(121)], 492),
        ("a poll: 10 reg. + 16 inputs + 1 write",
         [struct.pack(">BHH", 4, 0, 10), struct.pack(">BHH", 2, 0, 16), struct.pack(">BHH", 6, 300, 5)], 8),
    ]
    saved = None
    if reads_only:
        tests = [t for t in tests if all(p[0] < 5 for p in t[1])]
    else:
        c = Client(host, port)
        saved = read_all(c)
        c.close()
    rows = []
    for name, pdus, size in tests:
        rate, times = measure(host, port, pdus, seconds, clients)
        times.sort()
        rows.append((name, rate, rate * size / 1000, statistics.median(times), times[int(len(times) * 0.99)], times[-1]))
        if not markdown:
            print(f"  {name:38} {rate:6.0f} req/s {rows[-1][2]:7.1f} kB/s   "
                  f"median {rows[-1][3]:6.2f} ms  99% {rows[-1][4]:6.2f}  max {rows[-1][5]:6.2f}", flush=True)
        time.sleep(0.2)
    if saved:
        c = Client(host, port)
        put_back(c, saved)
        c.close()
    if markdown:
        print("| Request (function) | Requests/s | Data kB/s | Median ms | 99% ms | Max ms |")
        print("|---|---:|---:|---:|---:|---:|")
        for name, rate, kb, med, p99, worst in rows:
            print(f"| {name} | {rate:.0f} | {kb:.1f} | {med:.2f} | {p99:.2f} | {worst:.2f} |")


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("host")
    p.add_argument("--port", type=int, default=502)
    p.add_argument("--check", action="store_true", help="only the protocol check")
    p.add_argument("--bench", action="store_true", help="only the measurements")
    p.add_argument("--read-only-bench", action="store_true", help="measure reads only; writes nothing")
    p.add_argument("--ops", type=int, default=300, help="random operations in the check (default 300)")
    p.add_argument("--seed", type=int, default=1, help="of the random operations")
    p.add_argument("--clients", type=int, default=1, help="clients at once in the bench (default 1, at most 5)")
    p.add_argument("--seconds", type=float, default=3, help="per measurement (default 3)")
    p.add_argument("--markdown", action="store_true", help="the measurements as a Markdown table")
    args = p.parse_args()

    if args.read_only_bench:
        bench(args.host, args.port, args.seconds, args.clients, args.markdown, True)
        return 0
    c = Client(args.host, args.port)
    try:
        who = identify(c)
    except (ModbusError, OSError) as e:
        who = [f"no identification: {e}"]
    c.close()
    print(f"{args.host}:{args.port}: {', '.join(who)}")
    if who[0] != "micropython-rs":
        print("This is not the simulated device: stopped, nothing was written.")
        return 2
    time.sleep(0.2)
    failed = 0
    if not args.bench:
        t = check(args.host, args.port, args.ops, args.seed)
        print(f"{t.passed} passed, {t.failed} failed")
        failed = t.failed
        time.sleep(0.5)
    if not args.check:
        bench(args.host, args.port, args.seconds, args.clients, args.markdown, False)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
