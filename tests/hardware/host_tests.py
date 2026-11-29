"""Host-side hardware tests: the board's REPL driven over its serial port as
a person uses it (keystrokes, Ctrl-C, paste mode, Ctrl-D), typing at human
speed, and resets (the board must come back). Used by run.py."""

import time

import serial


def _open(port):
    for k in range(30):
        try:
            return serial.Serial(port, 115200, timeout=0.1, write_timeout=5)
        except Exception:
            if k == 29:
                raise
            time.sleep(0.2)


def _read_for(s, seconds):
    end, buf = time.time() + seconds, b""
    while time.time() < end:
        buf += s.read(4096)
    return buf.decode("utf-8", "replace").replace("\r\n", "\n")


def _send(s, data, wait=0.6):
    for b in data:
        s.write(bytes([b]))
        time.sleep(0.004)
    return _read_for(s, wait)


def _normal_repl(s):
    """Stops any script and goes to the normal REPL (Ctrl-B); its banner."""
    s.write(b"\r\x03\x03")
    time.sleep(0.3)
    s.read(65536)
    return _send(s, b"\x02", 1.0)


def repl_checks(port):
    """The REPL as a person uses it: (name, ok, output) for each check."""
    s = _open(port)
    out_list = []

    def check(name, ok, out):
        out_list.append((name, ok, "" if ok else repr(out[-200:])))

    try:
        out = _normal_repl(s)
        check("REPL banner", "micropython-rs" in out and "REPL on" in out and out.rstrip().endswith(">>>"), out)
        out = _send(s, b"x = 6 * 7\rprint(x)\r")
        check("REPL line and print", "\n42\n>>> " in out, out)
        out = _send(s, b"for i in range(3):\r    print(i * i)\r\r", 1.0)
        check("REPL block with ... prompt", "... " in out and "\n0\n1\n4\n>>> " in out, out)
        out = _send(s, b"\x1b[A\r")
        check("REPL up arrow repeats the last line", "42" in out, out)
        out = _send(s, b"print(12\x7f3)\r")
        check("REPL backspace", "\n13\n>>> " in out, out)
        out = _send(s, b"abc\x03")
        check("REPL Ctrl-C clears the line", "KeyboardInterrupt\n>>> " in out, out)
        out = _send(s, b"\x05", 0.5) + _send(s, b"def sq(v):\r    return v * v\rprint(sq(9))\r\x04", 1.0)
        check("REPL paste mode", "paste mode" in out and "81" in out and out.rstrip().endswith(">>>"), out)
        out = _send(s, b"1 / 0\r", 1.0)
        check("REPL traceback, then the prompt", "ZeroDivisionError" in out and out.rstrip().endswith(">>>"), out)
        out = _send(s, b"while True:\r    pass\r\r", 1.5) + _send(s, b"\x03", 1.5)
        check("REPL Ctrl-C stops an endless loop", "KeyboardInterrupt" in out and out.rstrip().endswith(">>>"), out)
        out = _send(s, b'print("alive", x)\r')
        check("REPL variables survive Ctrl-C", "alive 42" in out, out)
        out = _send(s, b"import gc\rprint(gc.mem_free() > 1000)\r", 1.5)
        check("REPL import (gc)", "\nTrue\n" in out, out)
        out = _send(s, b"\x04", 3.0)
        check("REPL Ctrl-D soft reset", "soft reboot" in out, out)
        s.write(b"\r\x03\x03")
        time.sleep(0.5)
        out = _send(s, b"print(x)\r", 1.0)
        check("REPL soft reset clears variables", "NameError" in out, out)
    finally:
        s.close()
    return out_list


def typing(port, lines):
    """Lines of 120 characters typed at 4 ms per key: how many arrived damaged."""
    s = _open(port)
    try:
        _normal_repl(s)
        text = "abcdefghijklmnopqrstuvwxyz0123456789" * 3
        damaged = 0
        for _ in range(lines):
            for b in ('print(len("%s"))' % text).encode():
                s.write(bytes([b]))
                time.sleep(0.004)
            s.write(b"\r")
            out = _read_for(s, 0.8)
            if str(len(text)) not in [line.strip() for line in out.splitlines()]:
                damaged += 1
        return damaged
    finally:
        s.close()


def _reset_and_back(port, open_board, code, wait=1.5, timeout=25):
    """Runs `code` (which resets the board) in the raw REPL, then waits for
    the board to answer again; its reset cause, or raises."""
    b = open_board(port)
    try:
        b.enter_raw()
        b.send_code(code)
    finally:
        b.serial.close()
    time.sleep(wait)
    end = time.time() + timeout
    last = None
    while time.time() < end:
        try:
            b = open_board(port, attempts=3)
            try:
                b.enter_raw()
                out, err = b.execute("import machine\nprint('cause', machine.reset_cause())", stream=False)
                b.exit_raw()
                text = out.decode("utf-8", "replace")
                if "cause" in text:
                    return int(text.split()[-1])
            finally:
                b.serial.close()
        except Exception as e:
            last = e
        time.sleep(0.5)
    raise TimeoutError("the board didn't come back (%s)" % last)


def _has(port, open_board, name):
    """Whether the board's build has the function `name`."""
    b = open_board(port)
    try:
        b.enter_raw()
        out, err = b.execute("try:\n    %s\n    print('yes')\nexcept NameError:\n    print('no')" % name, stream=False)
        b.exit_raw()
        return b"yes" in out
    finally:
        b.serial.close()


def run_all(port, slow, destructive, open_board, log):
    """(name, 'PASS'|'FAIL'|'SKIP', detail) for every host test."""
    results = []
    for name, ok, detail in repl_checks(port):
        results.append((name, "PASS" if ok else "FAIL", detail))
    lines = 28 if slow else 10
    damaged = typing(port, lines)
    results.append(("typing %d lines of 120 characters" % lines, "PASS" if damaged == 0 else "FAIL",
                    "%d lines damaged" % damaged if damaged else ""))
    try:
        cause = _reset_and_back(port, open_board, "import machine\nmachine.reset()\n")
        results.append(("machine.reset(): the board comes back", "PASS", ""))
        results.append(("reset_cause() after machine.reset() is SOFT_RESET", "PASS" if cause == 5 else "FAIL",
                        "" if cause == 5 else "got %d" % cause))
    except Exception as e:
        results.append(("machine.reset(): the board comes back", "FAIL", str(e)))
    if destructive and not _has(port, open_board, "wdt_feed"):
        results.append(("watchdog reset", "SKIP", "no watchdog in this build (wdt_feed)"))
    elif destructive:
        try:
            # A busy loop: sleep() feeds the watchdog on these boards
            cause = _reset_and_back(port, open_board,
                                    "import machine\nmachine.WDT(timeout=1000)\nwhile True:\n    pass\n", wait=3)
            results.append(("watchdog reset", "PASS" if cause == 3 else "FAIL",
                            "" if cause == 3 else "reset_cause %d, not WDT_RESET" % cause))
        except Exception as e:
            results.append(("watchdog reset", "FAIL", str(e)))
    else:
        results.append(("watchdog reset", "SKIP", "--destructive"))
    return results
