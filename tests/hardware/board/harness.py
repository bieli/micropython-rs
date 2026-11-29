# The harness every board test runs after (run.py fills in the __NAMES__).
# A check prints one line, `@@ PASS|FAIL|SKIP name :: detail`, which run.py
# collects; anything else a test prints is ignored.
#
# Tests are written flat (top-level `try:` blocks, no wrapper functions, no
# lambdas): the interpreter's call depth is small on some builds (4 nested
# calls at the top level on the TTGO with VGA, whose stack is 74 KB), and a
# class instantiation counts as two (the class and its __init__).
import time

CHIP = __CHIP__
FEATURES = __FEATURES__
FLOAT = __FLOAT__
PINS = __PINS__            # free pins: outputs, with pull-ups and pull-downs
ADC_PINS = __ADC__
BAD_PIN = __BAD_PIN__      # a pin the firmware must refuse (flash, SWD, reset)
LOOPBACK = __LOOPBACK__    # a peripheral can send and receive on one pin
COMMIT = __COMMIT__


def check(name, ok, detail=''):
    print('@@ %s %s :: %s' % ('PASS' if ok else 'FAIL', name, detail))
    return ok


def skip(name, why):
    print('@@ SKIP %s :: %s' % (name, why))


def done(name, e):
    # After a test's `except Exception as e`: a function or module the build
    # doesn't have is a SKIP (its name says which), anything else a FAIL
    kind = type(e).__name__
    if kind in ('NameError', 'ImportError'):
        skip(name, 'not in this build (%s: %s)' % (kind, e))
    else:
        print('@@ FAIL %s :: %s: %s' % (name, kind, e))


def ms_since(t0):
    return time.ticks_diff(time.ticks_ms(), t0)


# Two free pins (the first of PINS this build lets scripts use: a VGA build
# keeps some)
PIN = None
PIN2 = None
try:
    from machine import Pin
    for _p in PINS:
        try:
            Pin(_p, Pin.IN)
            if PIN is None:
                PIN = _p
            elif PIN2 is None:
                PIN2 = _p
        except ValueError:
            pass
except Exception:
    pass
