#!/usr/bin/env python3
"""Hardware regression tests: every feature, on every connected board.

    python3 tests/hardware/run.py                 # all connected boards, all tests
    python3 tests/hardware/run.py --flash         # reflash each board first (its own build options)
    python3 tests/hardware/run.py --port /dev/ttyACM1 --only pins,files
    python3 tests/hardware/run.py --list          # the boards it finds, and nothing else
    tests/hardware/run.sh                          # the same, with a dated report folder

It finds the boards by their USB IDs (/dev/ttyACM*, /dev/ttyUSB*), asks each
one what it is (`#@version`: chip, build features, float size, commit) and
runs three kinds of tests:

* host: the REPL as a person uses it (13 checks), typing at human speed, a
  reset with the board coming back (`--slow` adds 18 more typed lines and a
  watchdog reset: `--destructive`);
* conformance: tests/cpython/*.py run on the board, its output compared with
  CPython's (the .out files), where the build has what a script needs;
* board: tests/hardware/board/t_*.py, run on the board after a small harness:
  time, machine, pins, files, ADC, PWM, I2C, UART/SPI loopbacks, timers and
  pin interrupts, memory, and the board's own modules (display, vga, mic,
  imu, wifi). A check prints `@@ PASS|FAIL|SKIP name :: detail`; a feature
  the build doesn't have is a SKIP, not a FAIL.

Writes report.json and report.md (--report DIR); exit code 1 if anything
failed, 2 if no board answered. Needs pyserial.
"""

import argparse
import datetime
import glob
import json
import os
import re
import subprocess
import sys
import time

# No __pycache__ next to tools/mpy.py or here
sys.dont_write_bytecode = True

HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))
sys.path.insert(0, os.path.join(REPO, "micropython-esp32", "tools"))
import mpy  # noqa: E402  (the raw REPL client: Board, board_version, flash_command)

sys.path.insert(0, HERE)
import host_tests  # noqa: E402

# USB IDs of the boards' consoles
USB_IDS = {
    "1a86:55d4": "ESP32 + CH9102 (TTGO T-Display)",
    "1a86:7523": "CH340 (ESP32, or the ESP8266 NodeMCU)",
    "10c4:ea60": "ESP32 + CP210x",
    "303a:1001": "ESP32-S3/C3/C6 USB-Serial/JTAG",
    "2886:0062": "Seeed XIAO MG24 (SAMD11 CMSIS-DAP)",
    "1209:0001": "nRF52840 (micropython-rs USB)",
    "239a:00b3": "nRF52840 in its UF2 bootloader",
    "2e8a:000a": "RP2040 (micropython-rs USB; W5500-EVB-Pico or RP2040-Zero)",
    "2e8a:0005": "RP2040 running MicroPython",
    "2e8a:0003": "RP2040 in BOOTSEL (boot ROM)",
}

# Firmware too old to answer #@version (or a locked one: no REPL): with
# --flash, the build for its USB ID, with the REPL the tests talk to (the S3,
# C3 and C6 share an ID: they need firmware that answers)
DEFAULT_FLASH = {
    "1a86:55d4": {"chip": "esp32", "features": "tft,thonny", "level": "full", "float": "64"},
}

# What the board tests may use on each chip: free pins (outputs, with pulls),
# ADC pins, a pin the firmware must refuse, and whether a peripheral can
# loop back on one pin (TX and RX on the same pad)
CHIPS = {
    "esp32": dict(pins=[25, 26, 27, 32, 33], adc=[34, 36, 39], bad_pin=6, loopback=False),
    "esp32s3": dict(pins=[1, 2, 3, 4, 5], adc=[1, 2, 3], bad_pin=26, loopback=False),
    # (GPIO2 is a strapping pin, held high on the Super Mini: its pull-down reads 1)
    "esp32c3": dict(pins=[4, 5, 10], adc=[0, 1, 3], bad_pin=12, loopback=False),
    # XIAO ESP32-C6 D10, D8, D9, D3 (GPIO18-21); A0-A2; GPIO24 is the module's flash
    # (not yet run on a board)
    "esp32c6": dict(pins=[18, 19, 20, 21], adc=[0, 1, 2], bad_pin=24, loopback=False),
    "mg24": dict(pins=[33, 34, 35, 38], adc=[33, 34, 35], bad_pin=1, loopback=True),
    "nrf52840": dict(pins=[8, 6, 17, 20], adc=[2, 29, 31], bad_pin=18, loopback=False),
    # NodeMCU D1, D2, D5, D6, D7; A0; GPIO6 is the flash's clock
    "esp8266": dict(pins=[5, 4, 14, 12, 13], adc=[0], bad_pin=6, loopback=False),
    # W5500-EVB-Pico: GP2-5 free; GP26-28 ADC; GP17 is the W5500's chip select
    "rp2040": dict(pins=[2, 3, 4, 5], adc=[26, 27, 28], bad_pin=17, loopback=False),
    # The RP2040-Zero (built BOARD=zero): no W5500, so GP16-29 are free; GP30 doesn't exist
    "rp2040-zero": dict(pins=[2, 3, 4, 5], adc=[26, 27, 28], bad_pin=30, loopback=False),
}

# Conformance scripts and what they need from the build
CONFORMANCE = {
    "builtins_values": {},
    "bytes": {},
    "classes": {},
    "closures": {},
    "comprehensions": {},
    "containers": {},
    "exceptions": {},
    "files": {"files": True},
    "floats": {"float": "64"},
    "formatting": {},
    "functions": {},
    "modules": {"files": True},
    "readme_examples": {},
}


def usb_id(tty):
    """'vvvv:pppp' of a /dev/tty*'s USB device, or None."""
    path = os.path.realpath(os.path.join("/sys/class/tty", os.path.basename(tty), "device"))
    for _ in range(4):
        try:
            vid = open(os.path.join(path, "idVendor")).read().strip()
            pid = open(os.path.join(path, "idProduct")).read().strip()
            return vid + ":" + pid
        except OSError:
            path = os.path.dirname(path)
    return None


def find_ports():
    return sorted(glob.glob("/dev/ttyACM*") + glob.glob("/dev/ttyUSB*"))


def open_board(port, attempts=30):
    """mpy.Board on `port`, retrying while udev grants access. Writes time
    out after 5 s: a board whose firmware is stuck doesn't read its input,
    and a USB-Serial/JTAG or CDC port then blocks a write forever."""
    for k in range(attempts):
        try:
            board = mpy.Board(port, 115200)
            board.serial.write_timeout = 5
            return board
        except Exception:
            if k == attempts - 1:
                raise
            time.sleep(0.2)


def board_info(port):
    """(info dict from #@version, error text)."""
    try:
        board = open_board(port)
    except Exception as e:
        return None, "can't open: %s" % e
    try:
        board.enter_raw()
        info = mpy.board_version(board)
        board.exit_raw()
        return info, None if info else "no #@version answer (other firmware?)"
    except Exception as e:
        return None, "no raw REPL: %s" % e
    finally:
        board.serial.close()


def has_files(port):
    """Whether the board has a file system (`#@ls` answers)."""
    board = open_board(port)
    try:
        board.enter_raw()
        out, err = board.execute("#@ls", stream=False)
        board.exit_raw()
        return not err
    except Exception:
        return False
    finally:
        board.serial.close()


def run_on_board(port, code, timeout=120):
    """Runs `code` in a fresh session of the raw REPL (a soft reset first:
    each script gets the whole memory; main.py doesn't run in the raw REPL):
    (output text, error text). A script still running after `timeout`
    seconds (printing or not) is stopped with Ctrl-C and reported."""
    board = open_board(port)
    board.serial.timeout = 0.05
    try:
        board.enter_raw()
        board.soft_reset()
        board.send_code(code)
        # The reply: output, \x04, error text, \x04, then the prompt '>'
        reply = b""
        end = time.time() + timeout
        while reply.count(b"\x04") < 2:
            reply += board.serial.read(4096)
            if time.time() > end:
                board.serial.write(b"\x03\x03")
                time.sleep(0.5)
                board.serial.read(65536)
                output = reply.split(b"\x04")[0].decode("utf-8", "replace")
                return output, "TimeoutError: still running after %d s (stopped)" % timeout
        output, error = reply.split(b"\x04")[:2]
        board.exit_raw()
        return output.decode("utf-8", "replace"), error.decode("utf-8", "replace")
    finally:
        board.serial.close()


def flash(port, info, log):
    """Reflashes the board with the firmware of its kind and build options."""
    folder = os.path.join(REPO, mpy.firmware_dir(info))
    cmd = mpy.flash_command(info)
    if info.get("chip", "").startswith(("esp32", "esp8266")):
        cmd += " PORT=" + port
    log("  flashing: (cd %s && %s)" % (os.path.relpath(folder, REPO), cmd))
    r = subprocess.run(cmd, shell=True, cwd=folder, stdin=subprocess.DEVNULL,
                       capture_output=True, text=True, timeout=1800)
    text = r.stdout + r.stderr
    ok = ("Flashing has completed" in text or "firmware is running" in text
          or (r.returncode == 0 and "error" not in text.lower()))
    # ESP32 boards: the monitor after the flash fails without a terminal
    return ok, text[-600:]


def harness(info, port, chip):
    """The prelude every board test runs after: the board's facts and the
    check/skip/test helpers."""
    features = [f for f in info.get("features", "").split(",") if f]
    if chip == "rp2040" and "board-zero" in features:
        chip = "rp2040-zero"
    cfg = CHIPS.get(chip, CHIPS["esp32"])
    text = open(os.path.join(HERE, "board", "harness.py")).read()
    for key, value in dict(CHIP=repr(chip), FEATURES=repr(features), FLOAT=info.get("float", "64"),
                           PINS=repr(cfg["pins"]), ADC=repr(cfg["adc"]), BAD_PIN=repr(cfg["bad_pin"]),
                           LOOPBACK=repr(cfg["loopback"]), COMMIT=repr(info.get("commit", "?"))).items():
        text = text.replace("__%s__" % key, str(value))
    return text


# The detail may be empty: the line is stripped first, so "name :: " is
# "name ::" then (such checks were dropped without a word before)
RESULT = re.compile(r"^@@ (PASS|FAIL|SKIP) (.+?) ::(?: (.*))?$")


def parse_results(text):
    found = []
    for line in text.splitlines():
        m = RESULT.match(line.strip())
        if m:
            found.append((m.group(1), m.group(2), m.group(3) or ""))
    return found


def normalize(text):
    return "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").strip().splitlines())


def test_board(port, info, args, log):
    """All the tests for one board: a list of (category, status, name, detail)."""
    results = []

    def add(category, status, name, detail=""):
        results.append((category, status, name, detail))
        mark = {"PASS": "  ok  ", "FAIL": "  FAIL", "SKIP": "  skip"}[status]
        log("%s %-12s %s%s" % (mark, category, name, ("  (" + detail + ")") if detail and status != "PASS" else ""))

    chip = info.get("chip", "?")
    files = has_files(port)
    only = set(args.only.split(",")) if args.only else None

    def wanted(name):
        return only is None or any(o in name for o in only)

    # Host-side: the REPL, typing, a reset
    if wanted("host"):
        try:
            for name, status, detail in host_tests.run_all(port, slow=args.slow, destructive=args.destructive,
                                                            open_board=open_board, log=log):
                add("host", status, name, detail)
        except Exception as e:
            add("host", "FAIL", "host tests", "%s: %s" % (type(e).__name__, e))

    # Conformance: tests/cpython scripts on the board
    for name, needs in CONFORMANCE.items():
        if not (wanted("conformance") or (only and name in only)):
            continue
        if True:
            if needs.get("files") and not files:
                add("conformance", "SKIP", name, "no file system on this board")
                continue
            if needs.get("float") and info.get("float") != needs["float"]:
                add("conformance", "SKIP", name, "%s-bit floats on this build (CPython's are 64-bit)" % info.get("float"))
                continue
            src = open(os.path.join(REPO, "tests", "cpython", name + ".py")).read()
            expected = open(os.path.join(REPO, "tests", "cpython", name + ".out")).read()
            try:
                out, err = run_on_board(port, src)
            except Exception as e:
                add("conformance", "FAIL", name, "no answer: %s" % e)
                continue
            if err.strip():
                add("conformance", "FAIL", name, mpy.error_summary(err))
            elif normalize(out) != normalize(expected):
                got, want = normalize(out).splitlines(), normalize(expected).splitlines()
                k = next((i for i, (a, b) in enumerate(zip(got, want)) if a != b), min(len(got), len(want)))
                add("conformance", "FAIL", name, "line %d: got %r, CPython %r" % (
                    k + 1, got[k] if k < len(got) else "<end>", want[k] if k < len(want) else "<end>"))
            else:
                add("conformance", "PASS", name)

    # Board-side tests
    prelude = harness(info, port, chip)
    for path in sorted(glob.glob(os.path.join(HERE, "board", "t_*.py"))):
        group = os.path.basename(path)[2:-3]
        if not wanted(group):
            continue
        try:
            out, err = run_on_board(port, prelude + "\n" + open(path).read())
        except Exception as e:
            add(group, "FAIL", group, "no answer: %s" % e)
            continue
        found = parse_results(out)
        for status, name, detail in found:
            add(group, status, name, detail)
        if err.strip():
            add(group, "FAIL", group + " (script)", mpy.error_summary(err))
        elif not found:
            add(group, "FAIL", group, "no results printed")
    return results


def markdown(report):
    lines = ["# Hardware regression run, %s" % report["started"], ""]
    lines.append("| Board | Port | Firmware | Passed | Failed | Skipped |")
    lines.append("|---|---|---|---|---|---|")
    for b in report["boards"]:
        r = b["results"]
        count = lambda s: sum(1 for x in r if x["status"] == s)  # noqa: E731
        lines.append("| %s | %s | %s | %d | %d | %d |" % (
            b["name"], b["port"], b.get("firmware", b.get("error", "")), count("PASS"), count("FAIL"), count("SKIP")))
    for b in report["boards"]:
        lines += ["", "## %s (%s)" % (b["name"], b["port"]), ""]
        if b.get("error"):
            lines.append("Not tested: " + b["error"])
            continue
        lines.append("| Category | Test | Result | Detail |")
        lines.append("|---|---|---|---|")
        for x in b["results"]:
            lines.append("| %s | %s | %s | %s |" % (x["category"], x["name"], x["status"],
                                                   x["detail"].replace("|", "\\|")))
    return "\n".join(lines) + "\n"


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--port", action="append", help="test only this port (repeatable)")
    p.add_argument("--only", help="comma-separated parts: host, conformance, or board test groups (pins, files, ...)")
    p.add_argument("--flash", action="store_true", help="reflash each board first with its own build options")
    p.add_argument("--slow", action="store_true", help="longer tests (more typing)")
    p.add_argument("--destructive", action="store_true", help="tests that reset the board by its watchdog")
    p.add_argument("--list", action="store_true", help="only list the boards found")
    p.add_argument("--report", help="folder for report.json and report.md")
    args = p.parse_args()

    log_lines = []

    def log(text):
        print(text, flush=True)
        log_lines.append(text)

    ports = args.port or find_ports()
    report = {"started": datetime.datetime.now().isoformat(timespec="seconds"), "boards": []}
    for port in ports:
        kind = USB_IDS.get(usb_id(port) or "", "unknown USB device %s" % usb_id(port))
        info, error = board_info(port)
        name = kind
        if info:
            name = "%s [%s]" % (kind, info.get("chip", "?"))
        log("%s: %s%s" % (port, name, (" - firmware %s, %s" % (info.get("commit"), info.get("features") or "no features"))
                          if info else (" - " + error)))
        entry = {"port": port, "name": name, "usb": usb_id(port), "results": []}
        report["boards"].append(entry)
        if args.list:
            continue
        if not info and args.flash and usb_id(port) in DEFAULT_FLASH:
            info = dict(DEFAULT_FLASH[usb_id(port)])
            log("  %s: flashing the default build for this board" % error)
        elif not info:
            entry["error"] = error + ("" if args.flash else " (--flash installs the current firmware)")
            continue
        if args.flash:
            ok, text = flash(port, info, log)
            if not ok:
                entry["error"] = "flash failed: " + text
                log("  flash failed:\n" + text)
                continue
            time.sleep(3)
            info, error = board_info(port)
            if not info:
                entry["error"] = "no answer after flashing: %s" % error
                continue
            log("  now firmware %s" % info.get("commit"))
        entry["firmware"] = "%s (%s)" % (info.get("commit"), info.get("features") or "-")
        entry["info"] = info
        start = time.time()
        results = test_board(port, info, args, log)
        entry["seconds"] = round(time.time() - start)
        entry["results"] = [dict(category=c, status=s, name=n, detail=d) for c, s, n, d in results]

    # Summary
    log("")
    log("%-58s %6s %6s %6s %6s" % ("board", "passed", "failed", "skipped", "s"))
    failed = 0
    tested = 0
    for b in report["boards"]:
        r = b["results"]
        n = {s: sum(1 for x in r if x["status"] == s) for s in ("PASS", "FAIL", "SKIP")}
        failed += n["FAIL"]
        tested += bool(r)
        log("%-58s %6d %6d %6d %6s" % ((b["name"] + " " + b["port"])[:58], n["PASS"], n["FAIL"], n["SKIP"],
                                        b.get("seconds", "-")))
        for x in r:
            if x["status"] == "FAIL":
                log("    FAIL %s/%s: %s" % (x["category"], x["name"], x["detail"]))
        if b.get("error"):
            log("    not tested: %s" % b["error"])
    if args.report:
        os.makedirs(args.report, exist_ok=True)
        with open(os.path.join(args.report, "report.json"), "w") as f:
            json.dump(report, f, indent=1)
        with open(os.path.join(args.report, "report.md"), "w") as f:
            f.write(markdown(report))
        with open(os.path.join(args.report, "log.txt"), "w") as f:
            f.write("\n".join(log_lines) + "\n")
        log("report: %s" % args.report)
    if args.list:
        return 0
    if not tested:
        return 2
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
