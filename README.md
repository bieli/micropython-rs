# micropython-rs

![CI status](https://github.com/bieli/micropython-rs/actions/workflows/ci.yml/badge.svg)
![github_tag](https://img.shields.io/github/v/tag/bieli/micropython-rs)
[![Crates.io](https://img.shields.io/crates/v/micropython_rs.svg)](https://crates.io/crates/micropython_rs)
[![docs.rs](https://img.shields.io/docsrs/micropython_rs)](https://docs.rs/micropython_rs)


MicroPython virtual machine written in RUST language for embedded systems


# Intro

A minimal, zero-dependency, `#![no_std]` Python interpreter written in Rust.

Designed from scratch to run on bare-metal microcontrollers (like ARM Cortex-M) **without** needing the Rust standard library (`std`) or a system allocator: all memory is fixed-size and given by your firmware.

---

## Why This Project?

If you are new to Rust or embedded development, this codebase is a clean, readable starting point to learn how interpreters work under the hood:

* **No system allocator:** Fixed-size arrays, string slices (`&str`) of the script source, and one fixed-size heap
  (a byte buffer you provide) with a garbage collector for strings built at runtime. No `Vec`, `String` or `alloc`.
* **Hardware Agnostic (`#![no_std]`):** Connects to any display, UART serial port, or terminal via a simple 1-method `Output` trait.
* **Modular & Easy to Read:** Split into small, self-contained files (`lexer.rs`, `ast_parser.rs`, `interpreter.rs`,
  `strings.rs`, `bytes.rs`, `containers.rs`, `heap.rs`, `flatfs.rs` and `lib.rs`).

---

## Quick Start (For Rust Beginners)

### 1. Prerequisites
Install Rust using rustup, then add the ARM Cortex-M target so you can test bare-metal builds:

```bash
rustup target add thumbv7em-none-eabihf
```

2. Run hello.py example
```bash
make run FILE=hello.py
```

3. Run all tests
```bash
make all
```

### On a PC, without a board (Linux, macOS, Windows)

The interpreter runs on PCs too, as `mpy-cli` ([`micropython-pc/`](micropython-pc), MicroPython's unix port in
spirit):

```bash
mpy-cli script.py [args...]     # run a script
mpy-cli                         # the REPL (also: mpy-cli --repl), the boards' protocol on stdin/stdout
mpy-cli --root DIR | --ram ...  # the scripts' files: DIR's (default: the current folder), or in RAM
mpy-cli --heap MB ...           # memory for objects (default 64)
mpy-cli --no-window ...         # no window for the TTGO's screen and inputs (pipes, tests)
```

Build it with `cd micropython-pc && cargo build --release` (`micropython-pc/target/release/mpy-cli`), or take a
ready binary: the [Desktop workflow](.github/workflows/desktop.yml) builds it for Linux, macOS and Windows on x86_64
and ARM64 (Raspberry Pi, Apple Silicon) on every push (the run's artifacts), and a `v*` tag publishes them as a
release. On top of the boards' interpreter a script gets:

| | On a PC |
|---|---|
| `time` | The boards' `time` module on the PC's clock, as MicroPython's unix port (and CPython): `time()` a float counting seconds since 1970-01-01 UTC, `localtime()` and `mktime()` in the PC's time zone, `gmtime()` UTC; `sleep(0.5)`, `sleep_ms`, `sleep_us`, `ticks_ms`/`ticks_us` from the start of the program (they don't wrap), `ticks_diff`, `ticks_add`, `time_ns()` |
| `input([prompt])` | A line from stdin without its line ending (`\n` or `\r\n`); `EOFError` at the end of the input. At the REPL it reads what's typed there |
| `sys.stdin` | stdin, the same bytes as `input()`: `read([n])`, `readline()`; `''` at the end of the input, as CPython; `select` waits for it |
| `sys.argv`, `sys.platform` | `['script.py', 'args', ...]` (`['']` at the REPL); `'linux'`, `'darwin'`, `'win32'` |
| exit status | 0; `sys.exit(n)`'s `n` (`sys.exit('message')`: the message on stderr, 1); 1 after an uncaught exception (the traceback on stderr); 130 after Ctrl-C; 2 for a script it can't open |
| Ctrl-C | `KeyboardInterrupt`, also in a `sleep()` or a waiting `input()` |
| `mpy-cli x.py \| head` | Ends quietly when the reader stops (status 141, as SIGPIPE) |
| line endings | Scripts with Windows (CRLF) or old Mac (CR) line endings run as CPython reads them |
| limits | The `host` [feature level](#feature-levels): 1000 nested calls as CPython's recursion limit (deeper: `RecursionError`, never a crash: the interpreter runs on a 256 MB stack with a stack floor), 8192 variables, a 64 MB heap (`--heap MB`). `hello.py` starts in under 10 ms with 7 MB of RAM; untouched heap and stack cost nothing |
| files | `open()`, `os` and `import` of `.py` modules work on a folder: the current one, or `--root DIR` (`--ram`: a board's flat file system in RAM, gone at the end). The folder is the script's `/`, with its subfolders: `os.mkdir`, `rmdir`, `chdir`, `getcwd`, `listdir(path)`, `ilistdir`, `stat` (folders as `S_IFDIR`), paths like `data/log.txt` or `/lib/x.py`, `import` from the current folder; `..` stops at the folder (`/..` is `/`), so a script can't reach outside it. Names are the PC's (spaces too), but not `\`, `:` or NUL; errors as CPython's (`EEXIST`, `ENOTEMPTY`, `EISDIR`, `ENOTDIR`). A file opened before a `chdir` stays the same file. `os.getcwd()` is `/` at the root (`/lib` below it), as on a board with littlefs, so Thonny (3.2.7 and 5.0) shows the folders. Writing works as in CPython: `open(name, 'w')` empties the file and each `write()` reaches it at once; a file never closed is still saved. No 32 KB limit; `os.statvfs()` reports 1 GB free, not the disk's |
| `display`, `buttons` | The TTGO T-Display's modules, the same calls and constants: its 240x135 screen in a window, scaled up (whole pixels when it fits), drawn with the board's embedded-graphics fonts and shapes; its LEFT and RIGHT buttons under it, clicked or pressed as keys (A or Left, D or Right), held for `LONG_MS` for a long press, both at once as on the board. The window opens at the first call; closing it ends `mpy-cli`; a script that ends leaves its picture up until then (the title says *finished*; the exit status is the script's). Without a display (SSH, CI) the script goes on unseen and `buttons.wait()` waits for Ctrl-C |
| analog inputs | The TTGO's, simulated: `adc_read(pin)`, `adc_mv(pin, [samples])`, `adc_vref()`, `battery_mv([samples])` and `machine.ADC` (`read()`, `read_u16()`, `read_uv()`) on GPIO36, GPIO39 and GPIO34 (the battery through the board's divider, halved), through the ESP32's 12-bit ADC as the firmware converts it (raw 0 below 142 mV, 4095 from 3.44 V). Reading one opens the window with a control for each input read: a level, a steady, sine, triangle, square or random wave (swing, period), noise; the battery's presets (USB only, low, full, charging). Defaults: a 4 s sine around 1.65 V on GPIO36, 1.2 V on GPIO39, a 3.95 V battery. `ADC(Pin(36))` stays simulated: a `Pin` without a mode takes no GPIO line |
| `machine`: `Pin`, `I2C`, `SPI`, `UART` | The PC's own hardware, with the boards' classes, so a Raspberry Pi (or a PC with a USB adapter) runs their scripts. **Linux:** `Pin(17)` is the first GPIO chip's line 17 (a Pi's GPIO17), `Pin('GPIO17')` a line by its name (on any chip: a Pi 5's header too), `Pin('gpiochip4:17')` either spelled out, through the kernel's GPIO character devices (Linux 5.10 and later): `IN`, `OUT`, `OPEN_DRAIN`, `PULL_UP`/`PULL_DOWN`, `value()`, `on()`, `off()`, `toggle()`, `irq()` on edges (callbacks between statements and during sleeps, which an edge wakes). `I2C(1)` is `/dev/i2c-1`: `scan()`, `readfrom`, `writeto`, `readfrom_mem`, `writeto_mem` (a repeated start), `readfrom_into`, `readfrom_mem_into`, or SMBus transfers on an adapter that only speaks SMBus (a PC's own: a register and up to 32 bytes at a time; `scan()` probes as `i2cdetect` does); a device that doesn't answer is `OSError` 19 (`ENODEV`), as on the boards. `SPI(0)` is `/dev/spidev0.0` (`SPI('0.1')`: chip select 1): `read`, `write`, `readinto`, `write_readinto` (and `write_read`, which returns the bytes), modes 0-3. The kernel's drivers own the pins and clocks: `scl=`, `sda=`, `freq=`, `sck=`... are accepted and left; `SoftI2C`/`SoftSPI` are `ValueError`. **Linux and macOS:** `UART('/dev/ttyUSB0', 115200, timeout=ms)`, a serial port by its name (`write`, `read`, `readinto`, `readline`, `any`; 8N1, no flow control). Errors are `OSError` with the errno and what it means (`[Errno 13] EACCES: /dev/i2c-1: permission denied (for the group 'i2c': sudo usermod -aG i2c $USER, ...)`); Windows has none of these yet (`ENODEV`) |
| `socket`, `json` | `socket` (also `usocket`) over the PC's network, with the boards' API: TCP clients and servers, UDP (`sendto`, `recvfrom`, `SO_BROADCAST`), IPv4 and IPv6, `getaddrinfo()`; an address may name a host (`('example.com', 80)`), as in CPython. `settimeout(s)` (then `OSError` 110 `ETIMEDOUT`), `setblocking(False)` (`recv()`: `EAGAIN`, 11; `read()`, `readinto()`: `None` when nothing is there, as MicroPython's streams), `settimeout(None)` waits for ever; Ctrl-C stops every wait. Errors carry MicroPython's (Linux's) errno numbers on every OS (`ECONNREFUSED` is 111 on Windows too); a name not found is `OSError(-2)`, as on MicroPython's unix port. `readline()`, `read()`, `readinto(buf, [n])`, `recv_into(buf, [n])`, `recvfrom_into(buf, [n])` (a `bytearray` or a `memoryview`), `makefile()`, `with`; `ssl` below. `select` (also `uselect`) waits for several sockets: `poll()` objects (`register`, `modify`, `unregister`, `poll(ms)`, `ipoll`; `POLLIN`, `POLLOUT`, `POLLERR`, `POLLHUP`) and `select.select(r, w, x, [s])`, looked at every 5 ms; `sys.stdin` too (see `sys.stdin` below). `json` (also `ujson`): the RP2040 port's, `dumps`/`loads`/`dump`/`load` without recursion |
| `ssl`, `urequests` | `ssl` (also `ussl`, `tls`): TLS 1.2 and 1.3 client sockets (rustls), MicroPython's API: `ssl.wrap_socket(sock, server_hostname=..., cert_reqs=..., cadata=...)`, `SSLContext(PROTOCOL_TLS_CLIENT)` (`verify_mode`, `load_verify_locations(cafile, cadata)`, `wrap_socket`), `getpeercert(True)` (DER); the TLS socket is a socket (`read`, `readline`, `recv_into`, timeouts, `select`). As MicroPython, a server's certificate is **not checked** unless asked: `cert_reqs=ssl.CERT_REQUIRED` checks it against Mozilla's root certificates (built in: the same on every OS) or `cadata`'s (DER or PEM), and the host's name; a refused one is `OSError` 5 with the reason (`invalid peer certificate: UnknownIssuer`, `certificate expired`, `not valid for name`). No TLS servers, no TLS 1.0/1.1. `urequests` (also `requests`): micropython-lib's `get`, `post`, `put`, `patch`, `delete`, `head` (`data`, `json`, `headers`, `auth=(user, password)`, `stream`, `timeout`, `allow_redirects`), `Response` with `status_code`, `reason`, `headers`, `url`, `ok`, `content`, `text`, `json()`, `raw` (the socket: `stream=True` leaves the body to read), `close()`; redirects followed (301, 302, 303 as a GET; 307, 308 as the same request; up to 10; Basic auth dropped for another server), chunked bodies; HTTP/1.0, http:// and https:// (not checked, as MicroPython's), IPv6 hosts (`http://[::1]:8080/`) |
| `umqtt.simple` | MQTT 3.1.1 client, micropython-lib's API (the ESP32's module): `MQTTClient(client_id, server, port=0, user, password, keepalive, ssl=False)`, `connect(clean_session, timeout)`, `publish(topic, msg, retain, qos)` (QoS 0 and 1), `subscribe(topic, qos)`, `set_callback`, `set_last_will`, `wait_msg()`, `check_msg()`, `ping()`, `disconnect()`; no TLS, no QoS 2, and no `ssl_params` (a function takes at most 8 parameters) |
| `network` | `WLAN(STA_IF)`: `active()` and `scan()` with the PC's Wi-Fi card, the boards' `(ssid, bssid, channel, RSSI, security, hidden)` tuples. Linux: NetworkManager (`nmcli`, a fresh scan, about 2 s); Windows: `netsh wlan` (the last scan Windows made; Windows 11 asks for the location permission); macOS: `system_profiler` (no BSSIDs; the names need the location permission). Signal percentages become dBm the way each system made them. No `connect()` or access point: the PC's own network connects it |

So the TTGO's apps run on a PC unchanged, the Wi-Fi scanner on the laptop's Wi-Fi card for one, the voltmeter on
inputs set in the window:

```bash
mpy-cli micropython-esp32/scripts/wifi_scanner.py     # or: make run FILE=micropython-esp32/scripts/wifi_scanner.py
mpy-cli micropython-esp32/scripts/voltmeter.py
```

The window is [egui](https://github.com/emilk/egui) (the `gui` feature, on by default; OpenGL, X11 and Wayland
are loaded when it opens, so `mpy-cli` needs no libraries to start); it makes the release binary 8.6 MB instead of
1.7 MB: `cargo build --release --no-default-features` leaves it out (`display` and `buttons` then work unseen).
Browsers can't scan Wi-Fi, so a WebAssembly build couldn't do this.

Still the boards' design underneath: at most 65 535 objects alive (object references are 16-bit: 70 000 strings in
a list are a `MemoryError`) and 255 functions. [ROADMAP](ROADMAP.md) phase 8 lists what's next.


## Supported Python subset

```python
STATUS_READY = 0x01               # hex, octal (0o17), binary (0b1010) literals, 1_000 separators

def wait_ready(max_tries):        # functions with parameters, return values, recursion
    tries = 0
    while tries < max_tries:      # while / break / continue
        if read_reg(0x10) & STATUS_READY:   # hardware calls return values
            return True
        tries += 1
        delay_ms(10)
    return False

if wait_ready(5) and not error_flag():   # and / or / not, True / False / None
    print('sensor ready')
elif 0 < retries <= 3:            # chained comparisons
    print('retrying')
else:
    print('giving up')

flags = 0
flags |= 1 << 3                   # bitwise & | ^ ~ << >> and augmented assignment
```

| Area | Supported |
|------|-----------|
| Values | `int` (64-bit), `float` (64-bit), `str`, `bytes`, `bool` (`True`/`False`), `None`, `list`, `tuple`, `dict`, `set`, `frozenset`, `range` |
| Containers | `[1, 2]`, `(1, 2)`, `{'k': v}`, `x[i]`, `x[a:b]`, `x[k] = v`, `del x[k]`, `lst[a:b] = items`, `del lst[a:b]`, `+`, `*`, `in`, `==`/`<`, comprehensions `[f(x) for x in it if c]` / `{k: v for ...}` (several `for` and `if` clauses), list methods `append extend insert pop remove index count clear reverse sort copy`, dict methods `get pop setdefault update keys values items clear copy`. Sets: `{1, 2}`, `set()`, `set(iterable)`, `{x for x in it}`, `in`, `len`, iteration, `\| & - ^` and `\|= &= -= ^=` (in place), subsets with `<= < >= >`, methods `add remove discard pop clear copy update union intersection difference symmetric_difference` (and their `_update` forms), `issubset issuperset isdisjoint`; elements must be hashable, as dict keys (no lists, dicts or sets). `frozenset(iterable)`: a set that can't change, so it can be a dict key or a set's element; the methods that don't change a set; `\| & - ^` give the left operand's type (`frozenset({1}) \| {2}` is a frozenset), and `{1} == frozenset({1})`. Unpacking in displays: `[*a, *b, x]`, `(*a, x)`, `{*a, *b}`, `{**d, 'k': v}` |
| Strings | Escapes (`'\n'`, `'\x41'`, `'\u263a'`), `+`, `*`, `len()`, `s[i]`, `s[a:b]`, `in` / `not in`, `str()`, `repr()`, `int(s, base)`, `ord()`, `chr()`, `s.encode()`, and methods `upper lower strip lstrip rstrip startswith endswith find rfind index rindex partition rpartition count replace split join isdigit isalpha isalnum isspace isupper islower` |
| Bytes | `b'...'` literals with escapes, `bytes()`, `bytes(n)`, `bytes(s, 'utf-8')`, `bytes([1, 2])` (any iterable of 0–255), `+`, `*`, `len()`, `b[i]` (an `int`), `b[a:b]`, `in`, `==`/`<`, `hex()`, `decode()`, the text methods (`split join strip replace upper find index partition count isdigit`...), `b'%s=%d' % (name, n)`; `bytearray` (changes in place) and `memoryview` (a part of one, without a copy): [Bytes](#bytes) |
| Modules | built in: `binascii` (`hexlify`, `unhexlify`, `b2a_base64`, `a2b_base64`), `struct` (`pack`, `unpack`, `pack_into`, `unpack_from`, `iter_unpack`, `calcsize`, `Struct`), `framebuf` (`FrameBuffer`: drawing for displays), `os` (files), `sys` (`path`, `version`, `platform`, `stdin`, `exit()`, ...), `builtins`; plus the native modules of the firmware (e.g. `display`) |
| Literals | `42`, `1_000`, `0x1F`, `0o17`, `0b1010`, `'single'`, `"double"`, `'''triple'''`, adjacent strings joined (`'ab' 'cd'`); lines join inside brackets and after `\` |
| Operators | `+ - * / // % **`, `& \| ^ ~ << >>`, `== != < <= > >=` (chainable), `in`, `not in`, `is`, `is not`, `and or not`, `a if c else b` |
| Assignment | `x = ...`, `a, b = b, a`, `(a, b) = ...`, `a = b = 0`, `x[k] = v`, `+= -= *= /= //= %= **= &= \|= ^= <<= >>=` (also `x[k] += v`), `del a, b`, `del x[k]` |
| Statements | `if`/`elif`/`else`, `while`, `for x in ...` (also `for k, v in d.items()`), `break`, `continue`, `pass`, `def`, `return`; `;` between statements (`x = 1; y = 2`) |
| Exceptions | `try`/`except`/`else`/`finally`, `except (A, B) as e`, `raise`, `raise X('msg')`, bare `raise`, `assert`; built-in classes such as `ValueError`, `KeyError`, `OSError`, `Exception` with CPython's hierarchy; `e.args`, `e.errno` |
| Functions | `def f(a, b=1, *args, **kwargs):`, keyword arguments `f(1, b=2)`, unpacking `f(*items, **options)`, `lambda x: x * 2`, functions as values (`key=len`, `handlers['up']()`), closures and decorators (`@logged`) |
| Classes | `class Dog(Animal):` with `__init__`, attributes (`self.x = v`, `self.n += 1`), methods, class attributes, `@classmethod`, `@staticmethod`, `@property` (and `@x.setter`, `property(get, set)`), `super()`, `__str__`/`__repr__`, `__enter__`/`__exit__` (`with`), operator methods (`__add__`, `__eq__`, `__lt__`, `__len__`, `__iter__`, ...), `isinstance`/`type`, your own exception classes (`class SensorError(OSError)`) |
| Calls | `print(..., sep=, end=)`, `abs`, `min`, `max`, `bool`, `len`, `list`, `tuple`, `dict`, `range`, `sorted(key=, reverse=)`, `reversed`, `sum`, `any`, `all`, `enumerate`, `zip`, `format`, `isinstance`, `type`, `hasattr`, `getattr`, `callable`, `hex`, `bin`, `oct`, `id`, `dir`, `globals()`, your own `def` functions, and hardware functions from `HardwareBridge` |
| Formatting | `'%5d mV' % v`, `'%s=%r' % (k, v)`, `'{:>8}'.format(s)`, `'{name}'.format(name=x)`, f-strings `f'{v:04x}'`, with fill, alignment, sign, width, `,` separators and `d x X o b c s r f %` |
| Scope | `global a, b` in a function, to assign globals (also creates them) |
| Modules | `import m`, `import m as x, n`, `from m import f, C as K`; `m.f(...)`, `m.CONST`, for native modules written in Rust and for your own `m.py` files ([Your own modules](#your-own-modules-py-files)). Dotted names are one module, not packages: `from umqtt.simple import MQTTClient` and `import umqtt.simple as m` (a frozen `umqtt.simple`, or the file `umqtt.simple.py`); a bare `import a.b` is a `SyntaxError` |

Not supported yet: complex numbers, generators (`yield`), `nonlocal`, starred assignment (`a, *rest = x`),
packages (`import a.b`).
See [ROADMAP.md](ROADMAP.md) for what's planned.

### Arithmetic operators

Integers are 64-bit (`i64`), floats double precision (`f64`, see [Floats](#floats)). Precedence goes from lowest to
highest, as in Python:

| Precedence | Operators | Associativity | Example |
|------------|-----------|---------------|---------|
| lowest | `or` | left, short-circuit | `0 or 5` → `5` |
| | `and` | left, short-circuit | `3 and 0` → `0` |
| | `not` | | `not a == b` → `not (a == b)` |
| | `==` `!=` `<` `<=` `>` `>=` | chained | `1 < x < 10` → `1 < x and x < 10` |
| | `\|` | left | |
| | `^` | left | |
| | `&` | left | `0xFF & 1 << 4` → `16` |
| | `<<` `>>` | left | `1 << 2 + 1` → `8` |
| | `+` `-` | left | `10 - 4 - 3` → `3` |
| | `*` `/` `//` `%` | left | `1 + 2 * 3` → `7` |
| | unary `-` `+` `~` | right | `-a * 3` → `(-a) * 3` |
| highest | `**` | right | `2 ** 3 ** 2` → `512`, `-2 ** 2` → `-4` |
| | `( ... )` | | `(1 + 2) * 3` → `9` |

Rules (they match CPython unless marked *differs*):

* `//` rounds toward −∞ (`-7 // 2` → `-4`), and `%` takes the sign of the divisor (`-7 % 3` → `2`).
* `/` always gives a float (`7 / 2` → `3.5`, `6 / 3` → `2.0`), and so does a negative power (`2 ** -1` → `0.5`).
* *Differs:* results that don't fit in `i64` raise `Error::Overflow`. CPython has unlimited-size integers.
* `x / 0`, `x // 0` and `x % 0` raise `Error::ZeroDivision`.
* Strings support `+` and `*` (see [Strings](#strings));
  other operators on strings, and mixing strings with numbers (`'a' + 1`), raise `Error::TypeError`.
* `bool` behaves as an integer (`True + 1` → `2`); `&`, `|`, `^` of two bools give a bool.
* `and`/`or` return one of their operands and skip the right side when the result is known,
  so `0 and f()` never calls `f`.
* Strings compare with each other (`'a' < 'b'`). `==`/`!=` between different types is `False`/`True`;
  ordering them (`1 < 'a'`) raises `Error::TypeError`.
* *Differs:* `<<` that doesn't fit in `i64` raises `Error::Overflow`; a negative shift count raises `Error::ValueError`.

### Floats

Double precision (`f64`), like MicroPython built with `MICROPY_FLOAT_IMPL_DOUBLE` (its ESP32 port uses single
precision by default, so it prints fewer digits). Checked against CPython by
[`tests/cpython/floats.py`](tests/cpython/floats.py), on the PC and on the ESP32.

```python
import math
print(7 / 2, 0.1 + 0.2, 1e16, 2 ** 0.5)       # 3.5 0.30000000000000004 1e+16 1.4142135623730951
print(-7.5 // 2, -7.5 % 2, round(2.5), round(2.675, 2), int(-3.9))   # -4.0 0.5 2 2.67 -3
print('%.2f V, %e, %g' % (3.14159, 1234.5, 1e-7), f'{0.1234:.1%}')   # 3.14 V, 1.234500e+03, 1e-07 12.3%
print(math.sqrt(2), math.floor(-2.5), math.log(8, 2), math.pi)       # 1.4142135623730951 -3 3.0 3.141592653589793
```

| Area | Supported |
|------|-----------|
| Literals | `1.5`, `.5`, `1.`, `1e3`, `2.5e-3`, `1_000.5` |
| Operators | `+ - * / // % **` with ints and floats mixed; `//` and `%` floor like Python (`-7.5 % 2` → `0.5`); comparisons, `==` between `1` and `1.0` (also as dict keys) |
| Built-ins | `float(x)` (also `'inf'`, `'nan'`, `'1_000.5'`), `int(x)` (towards zero), `round(x)` (half to even, an int), `round(x, n)`, `abs`, `min`, `max`, `sum`, `divmod`, `pow(x, y)`, `pow(x, y, m)`, `isinstance(x, float)` |
| `str()` / `repr()` | The shortest text that reads back as the same float, laid out like CPython: `0.1`, `1e+16`, `1.5e-05`, `inf`, `nan`, `-0.0` |
| Formatting | `%f %e %g %F %E %G`, `'{:.2f}'`, `'{:,.2f}'`, `'{:e}'`, `'{:g}'`, `'{:.1%}'`, `'{:.3}'`, f-strings; `'%d' % 3.7` → `'3'` |
| `math` | `pi e tau inf nan`, `sqrt pow exp expm1 log log2 log10`, `sin cos tan asin acos atan atan2`, `sinh cosh tanh asinh acosh atanh`, `floor ceil trunc` (ints), `fabs fmod modf frexp ldexp copysign hypot`, `isfinite isinf isnan`, `degrees radians`, `erf erfc gamma lgamma`, `factorial` |
| Errors | `1 / 0` `ZeroDivisionError`, `2.0 ** 10000` and `math.exp(1000)` `OverflowError`, `math.sqrt(-1)` and `math.log(0)` `ValueError`, `int(float('nan'))` `ValueError` |
| Hardware | Floats reach the `HardwareBridge` as `Arg::Float` (`arg.float()` also takes ints); `time.sleep(0.5)` works on the ESP32. A float where a function wants an int (`pin_write(2, 1.0)`) raises `TypeError`, as in MicroPython |

* *Like MicroPython, differs from CPython:* an int meeting a float is converted to a float first, so ints beyond 2**53
  compare and divide like their nearest float; `sum()` adds floats one by one (CPython 3.12 compensates rounding:
  `sum([0.1] * 10)` is `1.0` there, `0.9999999999999999` here and in CPython 3.11).
* *Differs:* a negative number to a fractional power (`(-8) ** (1/3)`) raises `ValueError`: CPython gives a complex
  number, which isn't supported.
* The math functions come from [`libm`](https://crates.io/crates/libm) (musl's, in Rust); results may differ from
  CPython's C library in the last binary digit for the transcendental ones (`sin`, `exp`, ...).
* Floats are part of the `medium` and `full` [feature levels](#feature-levels) (Cargo feature `float`). Without them,
  float literals and `/` raise `NotImplementedError`, as in MicroPython built without floats. On the ESP32 they add
  86 KB of flash (math functions 24 KB, Rust's float formatting and parsing 14 KB plus tables, the interpreter's
  float code 8 KB) and no RAM. A float addition in a loop is about 20 % slower than an int one; int-only loops got
  about 2 % slower.

#### Single precision (`float32`)

The Cargo feature `float32` (`make flash FLOAT=32` for the firmware) makes floats `f32`, like MicroPython's ESP32
port: 7 significant digits are printed (`1 / 3` → `0.3333333`, `0.1 + 0.2` → `0.3`), and results are rounded to
single precision (`16777217.0` → `16777216`, `1e39` → `inf`). The `math` functions use libm's `f32` versions
(`sinf`, `sqrtf`, ...). Floats still reach the `HardwareBridge` as `f64` (exactly).

Speed on the ESP32 (TTGO, 80 MHz): its FPU only does single precision, so `f64` runs in the ROM's software
routines (the `f64` firmware calls them from 377 places; the `f32` one has 670 FPU instructions instead).

Measured on a TTGO T-Display, release build, `CPU_MHZ=80`, the same board for both builds. *Native*: 10 000
rounds of the operation in Rust, without the interpreter (a temporary benchmark function in the firmware, not part
of it). *Python*: a 500-pass `for` loop with one line, time per pass, including the loop itself.

| Operation | `f64` (default) | `f32` (`FLOAT=32`) | `f32` vs `f64` |
|-----------|----------------:|-------------------:|---------------:|
| Native `a = a * 3 + 5` (`i64`, for comparison) | 264 ns | 264 ns | |
| Native `a = a * 1.0001 + 0.5` | 1924 ns | 175 ns | 11× faster |
| Native `a = 10 / (a + 1)` | 8302 ns | 2383 ns | 3.5× faster |
| Native `sqrt(x)` | 6148 ns | 2000 ns | 3.1× faster |
| Native `sin(x)` | 32 225 ns | 18 200 ns | 1.8× faster |
| Python `for i in range(500): pass` | 74 µs | 74 µs | the same |
| Python `x = (x * 3 + i) % 65536` (ints) | 236 µs | 247 µs | (build noise) |
| Python `y = y * 1.0001 + i * 0.5` | 258 µs | 254 µs | 2 % faster |
| Python `y = i / 7.3` | 183 µs | 183 µs | the same |
| Python `z = math.sin(i * 0.01)` | 406 µs | 352 µs | 13 % faster |
| Python `z = math.sqrt(i)` | 270 µs | 239 µs | 11 % faster |
| Python `s = '%.3f' % (i / 7)` | 571 µs | 597 µs | the same (formatting uses the `f64` value) |
| Python `v = adc_read(34) * 3.3 / 4095` and `c = (v - 0.5) * 100.0` | 617 µs | 681 µs | (build noise, ADC reads) |
| App image (TTGO build) | 424 KB | 418 KB | 6 KB smaller |
| REPL stack frame (holds the interpreter) | 22 640 B | 22 640 B | the same |

So the maths itself is 2-11 times faster (an `f32` multiply-add is even faster than an `i64` one), but a script
barely notices: running one line of Python costs 70-250 µs in this interpreter (it parses as it runs), against
about 2 µs for a software `f64` operation. Only scripts heavy on `math` functions gain about 10 %. Differences
within about ±5-10 % depend on the build (code placement in flash and IRAM): the int-only loop, which has no floats
at all, varied that much between the two firmwares. `f32` uses no less RAM: values are as large as the 64-bit ints
either way. The bigger speed-ups are `make flash CPU_MHZ=240` (3× for everything, "CPU clock" below) and the
planned bytecode compiler; `float32` is for MicroPython's behaviour (its digits and rounding), and 6 KB of flash.

How it works without a heap: the parser turns each expression into postfix (RPN) order in a fixed-size buffer.
For example, `(a + 2) * -3` becomes `[a, 2, Add, 3, Neg, Mul]`.
The interpreter then evaluates it with a small fixed-size value stack.
The limits are in `src/ast_parser.rs`:

| Constant | Value | Meaning |
|----------|-------|---------|
| `MAX_EXPR_ITEMS` | 64 | Operands and operators per statement, all call arguments and list elements included |
| `MAX_TARGETS` | 6 | Names in `a, b = ...` and `for a, b in ...` |
| `MAX_EXPR_DEPTH` | 16 | Nesting of parentheses and unary operators |
| `MAX_CALL_ARGS` | 16 | Arguments per function call (positional and keyword) |
| `MAX_PARAMS` | 8 | Parameters per `def` or `lambda` |

Going over a limit raises `Error::OutOfMemory`.

### Control flow and functions

Blocks are defined by indentation, as in Python (a tab counts to the next multiple of 8 columns).
A body can also be a single statement on the same line: `if x: led_on()`.

```python
def blink(times, ms):
    n = 0
    while n < times:
        led_on()
        delay_ms(ms)
        led_off()
        delay_ms(ms)
        n += 1

blink(3, 250)
```

* Function parameters and variables assigned inside a function are **local**. Globals can be read.
  To assign a global, declare it first, as in Python:

  ```python
  count = 0
  def press():
      global count
      count += 1
  ```

  Without `global`, `count += 1` inside the function raises `Error::UnknownIdentifier` (Python: `UnboundLocalError`).
* Functions are defined at the top level (or inside `if`/`while` at the top level). A `def` inside a `def` raises `Error::InvalidSyntax`.
* Parameters can have default values (`def blink(times, ms=250):`), evaluated once when `def` runs, as in Python.
  Calls can name arguments: `blink(3, ms=100)`. A missing, unknown or repeated argument raises `Error::TypeError`.
* Functions are values: `on_press = blink`, `sorted(names, key=len)`, `actions = {'up': up, 'down': down}`, and
  `lambda` makes small ones: `sorted(points, key=lambda p: p[1])`. Up to 32 `def` functions, methods and lambdas
  exist at a time (`MAX_FUNCS`); a lambda or method takes one slot however often it's made, and the slots of ones
  nothing refers to any more are reclaimed by the garbage collector.
* `*args` collects extra positional arguments into a tuple, `**kwargs` extra keyword arguments into a dict, and
  `f(*items, **options)` unpacks them in a call.
* A function or lambda made inside a function is a **closure**: it remembers the values the enclosing function's
  variables had when it was made (Python remembers the variables themselves; for decorators and callbacks it's the
  same), so decorators work:

```python
def logged(fn):
    def wrapper(*args, **kwargs):
        result = fn(*args, **kwargs)
        print(fn.__name__, args, '->', result)
        return result
    return wrapper

@logged
def area(w, h=1):
    return w * h

area(3, h=4)                                  # area (3,) -> 12
```

```python
v = 1234
print('%5d mV' % v, '{:>8}|'.format('right'), f'{v:,} mV', f'0x{v:04X}')   #  1234 mV    right| 1,234 mV 0x04D2
print('a', 'b', sep='-', end='!\n')                                         # a-b!
```
* `break`/`continue` outside a loop and `return` outside a function raise `Error::InvalidSyntax`,
  even in code that never runs, as Python does at compile time.
* Bad indentation raises `Error::IndentationError`.

How it works without a heap: the interpreter runs the source while parsing it and never builds a program in memory.
A `while` loop keeps a copy of the parser (96 bytes) from its header and jumps back to it after each pass.
A `def` stores where its body starts (a `ParserMark`: the source, the offset, line and indentation of its first
token, 28 bytes on a 32-bit chip) and rebuilds the parser there for each call; its parameters' names are offsets into
the same text. A function takes 116 bytes of the function table on a 32-bit chip (200 with a parser copy and `&str`
names: 96 slots are 8 KB smaller). A top-level `def` function is found by its name in that table, not in a variable,
so it costs no variable slot; a new `def` of the same name takes a new slot (the old function stays callable through
`g = f` taken before, as in Python, and is collected once nothing refers to it; `del f` the same). A block that
doesn't run is still parsed, so syntax errors are always reported.
The trade-off is speed: loop bodies are parsed again on every pass. The planned bytecode compiler will remove that cost.

Limits (in `src/interpreter.rs`), for the `full` [feature level](#feature-levels) (`minimal` / `medium` in brackets):

| Constant | Value | Meaning | Error |
|----------|-------|---------|-------|
| `MAX_VARS` | 128 (48 / 96) | Variables: globals plus the locals of all active calls | `OutOfMemory` |
| `MAX_FUNCS` | 96 (16 / 32) | `def` functions, methods and lambdas (the firmware's `machine` module takes 48, `network` 11) | `OutOfMemory` |
| `MAX_GLOBAL_DECLS` | 16 (8 / 16) | Names declared `global` by all active calls together | `OutOfMemory` |
| `MAX_CALL_DEPTH` | 8 (6 / 8; `host`: 1000) | Nested function calls, recursion included | `RecursionLimit` |
| `MAX_NESTING` | 40 (24 / 40) | Nested blocks (`if`/`while`/function bodies) running at once | `RecursionLimit` |

Native stack use grows with each nested call (an RPN buffer and parser state per call, about 7.8 KB on the ESP32,
see [Stack budget](#stack-budget-measured-on-the-esp32)), which is why `MAX_CALL_DEPTH` is small. On a 64-bit host the `Interpreter` struct is about 45 KB (including the 128 variable
slots, the 128-value stack, the 512-entry object table of the heap and the 96-slot function table); on the ESP32 it's about 30 KB.

### Strings

```python
name = 'TTGO'
msg = 'Hello, ' + name + '!\t\x41'           # escapes are decoded
print(msg, len(msg), repr(msg))              # Hello, TTGO!	A 14 'Hello, TTGO!\tA'
print(msg.upper(), msg[7:11], msg[-3:], 'GO' in msg, msg.find('!'))
print('v=' + str(adc_vref()) + ' mV', int('0x1F', 16), chr(9786), ord('A'))
```

* Indices and lengths count characters (Unicode code points), like Python: `len('héllo')` is 5.
* `repr()` returns a valid Python literal (quotes and escapes chosen like CPython), which is also what the REPL echoes.
* `str(s)` returns `s` itself (strings never change); a missing index raises `Error::IndexError`, `int('x')` raises
  `Error::ValueError`.
* All test expressions are checked against CPython. Formatting (`%`, `format()`, f-strings) is described under
  [Control flow and functions](#control-flow-and-functions); a method can be taken without calling it
  (`up = s.upper`, `w = f.write`).

### Bytes

```python
import binascii
data = b'\x00\x10\xfe' + 'zażółć'.encode()
print(data, len(data), data[2], data.hex())   # b'\x00\x10\xfeza\xc5\xbc...' 13 254 0010fe7a61...
print(binascii.unhexlify('48656c6c6f').decode(), binascii.hexlify(b'OK'))   # Hello b'4f4b'
print(binascii.b2a_base64(b'me:pw'), binascii.a2b_base64('bWU6cHc='))      # b'bWU6cHc=\n' b'me:pw'
head, _, body = b'HTTP/1.0 200 OK\r\nX-T: 21\r\n\r\nhi'.partition(b'\r\n\r\n')
print(head.split(b'\r\n')[1].split(b': '), body.upper(), b'%s=%d' % (b't', 5))  # [b'X-T', b'21'] b'HI' b't=5'
```

`print()`, `str()` and `repr()` of bytes all give the `b'...'` literal, like Python. Bytes and strings never mix:
`b'a' + 'a'` raises `Error::TypeError` and `b'a' == 'a'` is `False`. Invalid hex digits and undecodable UTF-8 raise
`Error::ValueError` (CPython raises `binascii.Error` and `UnicodeDecodeError`, both subclasses of `ValueError`).
Bytes and bytearrays have str's text methods, on bytes: `split`, `join`, `strip`/`lstrip`/`rstrip`, `replace`,
`upper`/`lower`, `count`, `find`/`rfind`/`index`/`rindex` (with start and end), `partition`/`rpartition`,
`startswith`, `endswith` and the `is...` tests; letters, digits and white space are ASCII's, as in CPython, and a
bytearray's methods make bytearrays. `b'...' % args` formats as CPython's: `%s` and `%b` take bytes-like values
only (a str is a `TypeError`), `%c` an int 0-255 or one byte, `%d`, `%x`, `%r`... as for strings.

`bytearray` is bytes that change in place: the buffer that `readinto()`, `readfrom_into()` and the other `*_into`
methods fill (files, sockets, `machine`'s I2C, SPI and UART):

```python
buf = bytearray(4)                  # 4 zero bytes; also bytearray(b'..'), bytearray([1, 2]), bytearray('s', 'utf-8')
buf[0] = 0xff                       # an int 0-255
buf[1:3] = b'ab'                    # a slice takes any bytes, bytearray or iterable of ints, of any length
buf.append(1); buf.extend(b'xy')    # also insert, pop, remove, clear, copy; += extends it
print(buf, len(buf), buf == b'\xffab\x00\x01xy', bytes(buf))
with open('data.bin', 'rb') as f:
    n = f.readinto(buf)             # the bytes read (0 at the end)
```

It works everywhere bytes do (`in`, comparisons, `decode`, `hex`, `find`, iteration, as an argument of the boards'
functions); a slice, `+` and `*` of a bytearray give a new bytearray. It changes in place, so every name for it
sees the change, and it can't be a dict key or a set element (`TypeError`). Its length is its object's: each
`append` grows it by one byte (at the top of the heap, in place; elsewhere it moves there once).

`memoryview(buf)` is a window on a bytearray (or bytes) without a copy: its slices are views of the same bytes, so a
reader can fill a part of a buffer, and a view goes wherever bytes are read (`len`, `==`, `in`, iteration,
`bytes()`, `f.write()`, `struct`, the boards' functions):

```python
buf = bytearray(8)
mv = memoryview(buf)
n = uart.readinto(mv[2:])           # into buf[2:], in place (uart: a machine.UART)
mv[0:2] = b'ok'                     # a slice of a view takes exactly as many bytes (ValueError otherwise)
i2c.writeto(0x3c, mv[:2 + n])       # no copy of the bytes for the call
print(mv[0], len(mv[4:]), mv[:2].tobytes(), mv[:2].hex(), mv[:2].tolist())
```

A view on bytes is read-only (`TypeError`). `mv.nbytes`, `mv.readonly` and `mv.obj` (the bytes or bytearray it
views) are there; `itemsize` is 1 and `format` `'B'` (a view is always of bytes, so no `cast`). Unlike CPython, a
bytearray with views can still grow or shrink (a view then sees what is left of its range), `release()` does
nothing, and views can't be dict keys.

`struct` packs values into bytes and back, CPython's module (also `import ustruct`): sensor registers, packets,
binary files.

```python
import struct
x, y, z = struct.unpack('<3h', i2c.readfrom_mem(0x68, 0x3b, 6))   # 3 little-endian int16
packet = struct.pack('>BHI', 1, 512, 123456)                       # big-endian (network order)
struct.pack_into('<H', buf, 6, 0xABCD)                             # into a bytearray (or a view) at 6
kind, length = struct.unpack_from('>BH', packet)                   # at an offset (0)
print(struct.calcsize('>BHI'))                                     # 7
for x, y in struct.iter_unpack('<hh', samples):                    # a tuple per 4 bytes
    print(x, y)
reg = struct.Struct('<3h')                                         # a format kept
x, y, z = reg.unpack(data); print(reg.size, reg.format)            # 6 <3h
```

Formats as in CPython: `<` little-endian, `>` or `!` big-endian, `=` native order without alignment, `@` (the
default) native with alignment; codes `x c b B ? h H i I l L q Q f d s` with repeat counts (`3h`; `4s` is 4
bytes). Native is little-endian with a 32-bit board's sizes everywhere: `l` is 4 bytes (CPython's on a 64-bit PC
is 8), so give `<` or `>` for data that travels. `f` and `d` need floats (not at the `minimal` level). CPython's
`struct.error` is a `ValueError` here (a bad format, a value out of range, the wrong number of values, a buffer of
the wrong size), or a `TypeError` (a value of the wrong type); a `Q` above 2\*\*63-1 can't be unpacked
(`OverflowError`: ints are 64-bit). `iter_unpack` gives a list (CPython: an iterator). `struct.Struct(fmt)` has
`pack`, `unpack`, `pack_into`, `unpack_from`, `iter_unpack`, `size` and `format`; MicroPython has neither.

### Exceptions

```python
def read_sensor(pin):
    if pin not in (32, 33, 34, 35, 36, 39):
        raise ValueError('not an ADC1 pin: ' + str(pin))
    return adc_read(pin)

try:
    mv = read_sensor(5)
except ValueError as e:
    print('config error:', e)                   # config error: not an ADC1 pin: 5
except OSError:
    print('sensor failed')
finally:
    led_off()                                   # runs in every case
```

* Errors of the interpreter are Python exceptions: `1 // 0` raises `ZeroDivisionError`, `{}['k']` a `KeyError`, a
  failing flash file operation an `OSError`, and so on, with CPython's class hierarchy (`except LookupError` catches
  both `KeyError` and `IndexError`; `except Exception` catches all of them).
* An uncaught exception prints a Python traceback on the board (and in Thonny / mpremote):
  `Traceback (most recent call last):`, `File "<stdin>", line 4, in <module>`, `ValueError: not an ADC1 pin: 5`.
* Can't be caught: syntax errors (like in Python, where they happen before the code runs) and the step limit.
  **Ctrl-C** raises `KeyboardInterrupt`, which `except KeyboardInterrupt:` catches, but a bare `except:` doesn't,
  unlike CPython: a `while True: try: ... except: pass` loop can still be stopped.
* Not supported yet: your own exception classes (they need classes), exception chaining (`raise X from Y` ignores
  `Y`), and tracebacks through function calls (the line is where the exception happened).

### Classes

```python
class Sensor:
    count = 0                                   # class attribute

    def __init__(self, pin, name='sensor'):
        self.pin = pin
        self.name = name
        Sensor.count += 1

    def read(self):
        return adc_mv(self.pin)

    def __str__(self):
        return '%s on pin %d' % (self.name, self.pin)

    @classmethod
    def made(cls):
        return cls.count

class Battery(Sensor):
    def __init__(self):
        super().__init__(35, 'battery')

    def read(self):
        return super().read() * 2               # a voltage divider halves it

class SensorError(OSError):                     # your own exceptions
    pass

class Logged:                                   # a mixin
    @property
    def label(self):                            # read as bat.label
        return '[%s]' % self.name

class LoggedBattery(Logged, Battery):           # several bases
    pass

bat = Battery()
print(bat, bat.read(), Sensor.made(), isinstance(bat, Sensor))   # battery on pin 35 4120 1 True
print(LoggedBattery().label)                    # [battery]
```

* A class is a heap object with a dict of its attributes; an instance has a dict of its own. Attributes are looked
  up in the instance, then the class and its bases. With several bases (`class C(A, B)`, up to 8) the bases are
  searched in Python's method resolution order (C3, as CPython: a base shared by two comes after both), worked out
  when the class is made (bases that can't be ordered, or one given twice: `TypeError`). `super()` works in methods
  and follows the same order from the method's class, so in a diamond each class's `__init__` runs once, and a last
  `super().__init__()` calls `object`'s, which does nothing. An exception class can take a mixin
  (`class SensorError(Coded, ValueError)`).
* `@property` (with `@x.setter`, or `property(get, set)`) makes an attribute read and set through methods; it goes
  before the instance's own attributes, as in Python, and one without a setter is read-only (`AttributeError`).
* `__init__`, `__str__`, `__repr__` (also inside lists: `print([p1, p2])`), `__enter__`/`__exit__` (`with obj as x:`),
  `__getitem__`, `__setitem__`, `__delitem__` (`obj[k]`, `obj[k] = v`, `del obj[k]`) and `__len__` are called by
  the interpreter (an instance without them: `TypeError`, as in CPython).
* Operators call the methods as in Python: `a + b` is `a.__add__(b)`, else `b.__radd__(a)` (one that returns
  `NotImplemented` passes it on), for `+ - * / // % ** & | ^ << >>`; `a += b` tries `__iadd__` first; `==`, `!=`,
  `<`, `<=`, `>`, `>=` (`__eq__`..., then the right operand's mirror method; `!=` is also `not __eq__`), so
  `sorted()`, `min()` and `max()` order instances; `x in obj` (`__contains__`), `-a` (`__neg__`), `~a`
  (`__invert__`), `abs(a)` (`__abs__`), `if a:` (`__bool__`, else `__len__`); `for x in obj`, `list(obj)` and
  comprehensions (`__iter__`, and `__next__` until it raises `StopIteration`), `iter()`, `next(it, [default])`.
  Unlike CPython: a comparison gives `True`/`False` (not what the method returned); `==` between lists, `in` on a
  list and dict keys compare instances by identity; no `__hash__`, `__getattr__`, `__int__`, `__index__`.
* Classes are defined at the top level (not inside a function). An exception class can't have `__init__`: its
  arguments are stored as given (`e.args`).
* The body of a `class` statement runs like a function call, so it can contain any statement: `import os` inside a
  class makes `cls.os`, as Thonny's helper class uses it.
* Checked against CPython like the rest (`tests/cpython/classes.py`, `closures.py`, `operators.py`).

### Lists, tuples and dicts

```python
readings = [adc_read(36) for _ in range(8)]          # a list comprehension
print(sum(readings) // len(readings), max(readings), sorted(readings)[:3])

pins = {'led': 2, 'button': 0}
pins['buzzer'] = 25
for name, pin in pins.items():
    print(name, pin)

counts = {}
for word in 'the cat the dog'.split():
    counts[word] = counts.get(word, 0) + 1
print(counts)                                        # {'the': 2, 'cat': 1, 'dog': 1}
x, y = 10, 20
x, y = y, x
```

* Lists, tuples, dicts and ranges are objects on the heap (see Memory below). `b = a` shares the list, as in Python:
  `b.append(1)` changes `a` too. A list grows as needed; a dict keeps insertion order. A dict of up to 31 entries
  finds a key by comparing them one by one (fastest for the small dicts of a microcontroller, and nothing extra in
  memory); a bigger one gets a **hash index** when a key is set, kept for the 4 most recently indexed dicts. The
  index (8-16 bytes an entry, a `bytes` object on the heap) is only a shortcut: a match is checked with `==`, so
  `d[5.0]` finds the key `5` and `d[True]` the key `1`; without an index (no room for one) keys are compared one by
  one. It's never made by collecting, and an allocation that fails even after a collection frees every index and
  collects again, so an index can't cause a `MemoryError`. On a PC (release build), 200 000 int keys take 0.10 s
  to build (168 s before), 50 000 string keys set and read 0.15 s (37 s); on the ESP32 it adds 3 KB of code and
  48 bytes of RAM.
* Dict keys can be numbers, strings, bytes, `None`, bools and tuples of those; a list or dict as a key raises
  `Error::TypeError`, a missing key `Error::KeyError`.
* Differences from CPython, to stay small: `d.keys()`, `d.values()`, `d.items()`, `enumerate()`, `zip()` and
  `reversed()` return lists, and a generator expression (`sum(x for x in a)`) is evaluated as a list. A
  comprehension has up to 4 `for` clauses, each with any number of `if`s (`[(x, y) for x in a if x for y in b if
  y if x < y]`: the loops nest as in CPython; a fifth `for` is a `SyntaxError`). Slices have no step (`a[::2]`).
  Containers nested more than 8 levels deep are printed as `[...]`.
* All behaviour above (results and error kinds) is checked against CPython.

**Memory.** A literal without escapes, and any slice of it, points into the script source and costs no memory.
Strings, bytes, lists, tuples and dicts created at runtime (`+`, `*`, `str()`, escapes, `upper()`, `hexlify()`,
`[...]`, `{...}`, ...) live in a fixed-size **heap**: a byte buffer the application passes to `Interpreter::with_heap`.
When it's full, a **mark-and-sweep garbage collector** keeps everything reachable from variables and from the value
stack (the operands of every expression being evaluated, including those of calling functions, and the iterables of
running `for` loops), and everything inside reachable lists and dicts. It frees the rest (cycles included) and moves
the survivors together. Values refer to heap objects through handles, so moving them is safe. Limits: the buffer size
and the object table: the heap's own has 512 entries at the `full` level, 256 at `minimal` and `medium`
(`heap::MAX_OBJECTS`; every string inside a list counts, and the frozen modules keep about 250: `machine` 160,
`network` 65); `Interpreter::with_heap_table(&mut [HeapEntry::FREE; N])` gives it any size up to 65 535 (12 bytes an
entry; one per 32-64 bytes of heap suits most scripts). Beyond either, `Error::OutOfMemory`.

The collector is built for big heaps too: its work list is 64 entries on the stack (containers beyond that are marked
"deferred" in the table and picked up afterwards), it looks only at the table entries below the highest one in use,
and compaction orders the survivors by a radix sort of (offset, index) pairs in the heap's free memory (16 bytes a
survivor; when that's not free, an in-place heapsort): no memory proportional to the table on the stack, and
O(n log n) or better.
`gc.mem_free()` and `gc.objects_free()` show how much of each is left, `gc.collect()` frees garbage at once.
Without a heap, creating strings or containers raises `Error::OutOfMemory`; everything else works.

```rust
let mut heap = [0u8; 16 * 1024];
let mut vm = Interpreter::new(&mut uart).with_heap(&mut heap);
vm.eval("print('a' + 'b' * 3)")?;                     // abbb
let (used, capacity, objects, collections) = vm.heap_stats();
```

The ESP32 firmware gives the interpreter a 32 KB heap (static memory, not the stack). On the TTGO, a loop creating
2 000 strings in it takes 1.6 s, with the collector running as needed. Everything in this section is also checked on
the board: the scripts in `tests/cpython/` print exactly what CPython prints when they run on the TTGO
(`tools/mpy.py run tests/cpython/classes.py`, ...).

### Function calls

Calls are expressions, so they can be nested and combined with operators: `print(f(g(1), 2 + h()))`.

* `print(...)` is built in. It prints its arguments separated by spaces and returns `None`.
* Your own `def` functions are looked up next.
* Every other name is passed to your `HardwareBridge` (see [Connecting hardware](#connecting-hardware-hardwarebridge)).
  Arguments are integers, bools (passed as 0/1) or strings; `None` is a `TypeError`.
  The bridge returns `Ok(Some(n))` to give the script a value, or `Ok(None)` for `None`.
* `help()` lists the built-ins, the script's `def` functions, and the bridge's functions and constants.
* All arguments are evaluated before the call runs. If one fails, nothing is printed or sent to hardware.

### Errors, line numbers and running safely on a device

`eval()` returns an `Error`, and `error_line()` tells you where it happened:

```rust
if let Err(err) = vm.eval(script) {
    match vm.error_line() {
        Some(line) => print!("Error at line {}: ", line),
        None => print!("Error: "),
    }
    vm.write_exception(err, &mut uart);    // `ZeroDivisionError: division by zero`, `ValueError: bad`
    println!();
}
```

`Error` says what went wrong (`Error::ZeroDivision`, ...). A script's own `raise` returns `Error::Exception`;
`write_exception` prints its class and message, the way Python's traceback ends (`print_exception` writes to the
interpreter's own `Output`).

Syntax errors point at the offending token, and runtime errors at the statement that failed.
`write_traceback(err, "<stdin>", &mut uart)` prints the whole traceback as MicroPython does (the firmware's REPL,
the host REPL and `mpy-cli` use it). An error in an imported module's code names that module's file and line, under
the script's line that led there; `error_file()` and `error_caller_line()` give the same in code:

```text
Traceback (most recent call last):
  File "<stdin>", line 3, in <module>
  File "sensors.py", line 5, in <module>
ZeroDivisionError: division by zero
```

A statement too big for the parser's fixed buffers (64 RPN items, 16 levels of nesting) is a
`SyntaxError: expression too complex: split it into smaller statements` (`Error::TooComplex`) at the statement's
first line. A `MemoryError` can be caught even when the heap is completely full: the interpreter keeps one
exception object for it, made while there was room (as MicroPython does).

Two guards stop a script that runs too long, such as an accidental `while True:`:

```rust
use core::sync::atomic::{AtomicBool, Ordering};

static ABORT: AtomicBool = AtomicBool::new(false);   // set to true from a UART/button interrupt

vm.set_step_limit(Some(10_000));  // eval() returns Error::StepLimit after 10 000 statements/loop passes
vm.set_abort_flag(&ABORT);        // eval() returns Error::Interrupted once ABORT is true
```

The step budget starts over for each `eval()` call. The abort flag is checked before every statement and loop pass.
It's only read, so clear it yourself before the next run. The ESP32 firmware connects the abort flag to Ctrl-C on the serial port.

A third guard protects the native stack, which on a microcontroller is small and crashes the device when it
overflows:

```rust
// The stack grows down: below this address, scripts get a RecursionError
vm.set_stack_floor(Some(stack_bottom_address + 16 * 1024));
```

The interpreter compares the stack position (the address of a local variable) with the floor at every call, block
and expression, so deep recursion or deeply nested code raises `RecursionError` (`Error::RecursionLimit`), which a
script can catch. The margin is for what runs below the last check: hardware drivers, flash writes, interrupts. The
ESP32 firmware takes the bottom from esp-hal's linker script (`_stack_end_cpu0`) and keeps 16 KB.

#### Stack budget (measured on the ESP32)

Measured on a TTGO T-Display (release build, `FEATURES=tft`) with
[`scripts/stack_budget.py`](micropython-esp32/scripts/stack_budget.py). The firmware fills the unused stack with a
pattern at boot; `stack_peak()` returns the deepest point since its previous call and fills it again. The figures
include everything below the script: `main`, the REPL and `eval()`.

| Code | Peak stack |
|------|-----------:|
| A statement at the top level (`x = 1`) | 51.5 KB |
| Each further Python call (`def` function or method) | + 7.5 KB |
| Each nested block (`if`, `for`, `while`, `try`, `with`) | + 1.6 KB |
| Recursion until `RecursionError` (`MAX_CALL_DEPTH` = 8 calls) | 121.5 KB |
| Methods with `with`, `try`, `*args`/`**kwargs`, f-strings, comprehensions, until `RecursionError` | 149 KB |
| **Worst case found**: 4 nested blocks per call, until `RecursionError` (`MAX_NESTING` = 40) | **157 KB** |

The table above was measured before the function table moved out of the `Interpreter` struct (see below). The
main stack is what the 520 KB of RAM leaves after statics, the REPL's buffers in `dram2` and esp-hal; the
interpreter's limits stop scripts above the stack guard's floor (16 KB margin): the guard is the second line of
defense (with Wi-Fi it's the one that stops deep recursion).

The function table and the statement cache are statics of the firmware (`Interpreter::with_func_slots`,
`with_stmt_cache`), not part of the `Interpreter` struct: the struct is 15 KB on the ESP32 instead of 30, and starting
the REPL, which builds, moves and keeps it, needed about 40 KB of stack instead of 88 (`repl::run` 16 KB,
`new_interpreter` 15 KB, `from_parts` 8.6 KB). Since then `repl::run` builds the struct in its own frame (a helper that
returned it left a copy of it on the stack while a session started) and `from_parts` copies its big arrays from
constants (`[x; N]` expressions were built in temporaries first): starting a session takes `run`'s 16 KB alone. Measured on the TTGO with Wi-Fi (`FEATURES=tft,wifi`): a top-level
statement takes 37.6 KB of the 83.5 KB stack (before: 53.6 of 102 KB). A call with positional arguments only (most
calls) copies them from the value stack instead of building `CallArgs` (room for 16 positional and 16 keyword
arguments, 768 bytes) in a frame of its own: a Python call takes 5.5 KB of stack instead of 7.5, and 5 nested calls
fit next to the Wi-Fi driver (4 before); function calls got faster too (4.4 -> 5.0 thousand a second at 80 MHz).
Without Wi-Fi the stack is 162 KB. `make report` lists the biggest stack frames of a build.

#### Statement cache

The interpreter runs source text: without help, every pass of a loop lexes and parses each statement of its body
again, which was over half of a loop's time (callgrind on the PC: the lexer and parser took 50-70 % of the
instructions, the arithmetic under 2 %). `Interpreter::with_stmt_cache(&mut [StmtCache::EMPTY; N])` keeps up to `N`
parsed statements (direct-mapped by their place in the source; statements of up to 16 RPN items), so a loop's or a
function's body is parsed once. Each entry is about 0.5 KB on a 32-bit chip (1 KB on a 64-bit PC); the cache is
cleared by every `eval` (the REPL reuses its source memory). The firmware gives it 16 entries (8 on the ESP32 with
Wi-Fi: in main RAM, paid for by a 4 KB smaller Wi-Fi heap, 68 KB, of which the driver used at most 53 KB with the
station, the access point, scans and NTP at once); `mpy-cli` and the host REPL 64. On the PC a 300 000-pass loop
went from 0.31 to 0.11 s; on the ESP32 at 80 MHz (`machine.bench()`, thousands per second):

| Python test | Without the cache | With it |
|-------------|------------------:|--------:|
| int math `(x*3+i)%k` | 3.9 | 8.1 |
| float math `y*a+b` | 4.0 | 8.7 |
| function call | 3.4 | 4.5 |
| list append | 4.0 | 5.7 |
| dict set | 2.7 | 3.5 |
| `pin_write` | 1.9 | 2.5 |
| empty `for` loop | 11.0 | 11.5 |

The interpreter's tests run every script with and without a (3-entry) cache and compare the output, errors and
error lines.

On another MCU, budget about 52 KB for `eval()` plus 8 KB per call level you allow, or use a smaller [feature
level](#feature-levels) or lower `MAX_CALL_DEPTH` and `MAX_NESTING` and set the stack floor. Keep the `Interpreter`
(30 KB on 32-bit targets with the `full` level) in one place: build it
with `new()`/`with_hardware()` and the `set_` methods rather than moving it through the `with_` builders.

**No `unsafe` code.** The core library is `#![forbid(unsafe_code)]` (except the `link_section` attribute of the
`iram` feature, which the lint counts as unsafe; every other build proves the rest). The firmware's `unsafe` is in
the board code: re-acquiring peripherals, the stack painting and the static buffers.

**Speed on the ESP32 (`iram` feature).** The firmware enables the core library's `iram` feature, which puts the
interpreter's hot loop (lexer, parser, statement and expression evaluation, about 40 KB) into the `.rwtext` section,
i.e. the ESP32's internal instruction RAM. Running from flash, the loop missed the 32 KB flash cache all the time:
5000 empty `while` passes took 1.6 s instead of 0.9 s.

**CPU clock (`CPU_MHZ`).** The firmware runs the ESP32 at 80 MHz unless built with `CPU_MHZ=160` or `CPU_MHZ=240`
(esp-hal sets the clock once, at boot, so it can't change while running like MicroPython's `machine.freq(f)`).
Measured on the TTGO:

| `CPU_MHZ` | 5000 empty loops | 2000 arithmetic loops | `pin_write` | `led.value(1)` (`machine`) |
|----------:|-----------------:|----------------------:|------------:|---------------------------:|
| 80 (default) | 902 ms | 677 ms | 265 µs | 1165 µs |
| 160 | 451 ms | 339 ms | 145 µs | 600 µs |
| 240 | 301 ms | 226 ms | 120 µs | 425 µs |

The buses (UART, I²C, SPI) and PWM run from the 80 MHz peripheral clock, and `sleep_ms` and the ticks from a timer,
so they're the same at every clock (checked at 240 MHz: baud rates, loopbacks, `sleep_ms(1000)` = 1000.4 ms). A
faster clock draws more current, which matters on a battery.

## Using micropython-rs on a Microcontroller

Because the core library is #![no_std], you can embed it into any firmware project 
by implementing the Output trait for your hardware interface (UART, USB serial, LCD screen, etc.):

```rust
#![no_std]

use micropython_rs::{Interpreter, Output};

struct UartWriter;

impl Output for UartWriter {
    fn write_str(&mut self, s: &str) {
        // Send string bytes over your microcontroller's UART peripheral
    }
}

fn run_script() {
    let mut uart = UartWriter;
    let mut heap = [0u8; 8 * 1024];  // optional: memory for strings built at runtime
    let mut vm = Interpreter::new(&mut uart).with_heap(&mut heap);
    let _ = vm.eval("print('Hello from bare metal!')");
}
```

### Feature levels

The core library comes in three levels, chosen with Cargo features. `full` is the default; each level includes the
one before:

| Level | Python | Limits (functions / variables / call depth) |
|-------|--------|---------------------------------------------|
| `minimal` | ints, bools, `None`, strings, bytes, lists, tuples, dicts, comprehensions, `if`/`while`/`for`, `def` with defaults and keyword arguments, `lambda`, closures, decorators, exceptions, native modules and hardware functions, `builtins` | 16 / 48 / 6 |
| `medium` | + floats and `math`, classes (`class`, `super()`, `@classmethod`, `__str__`, `__call__`, your own exceptions), string formatting (`%`, `str.format`, f-strings, `format()`, `hex()`/`bin()`/`oct()`) | 32 / 96 / 8 |
| `full` | + files (`open()`, `os`), importing `.py` files and frozen modules, `sys`, `binascii`, `struct`, `framebuf`, `gc`: everything Thonny and mpremote need | 96 / 128 / 8 |
| `host` | `full` with a PC's limits ([`micropython-pc`](micropython-pc)): an `Interpreter` of about 0.5 MB, for a big native stack with `set_stack_floor` | functions from `with_func_slots` (255) / 8192 / 1000 |

```toml
micropython-rs = { path = "...", default-features = false, features = ["medium"] }
# or only the parts you need:
micropython-rs = { path = "...", default-features = false, features = ["minimal", "format"] }
```

The parts are `classes`, `format`, `files`, `modules` and `stdlib`. Without a part, its code isn't compiled
in (a small stub takes its place), and using it raises `NotImplementedError: not enabled in this build`;
`import os` / `import sys` raise `ImportError`. The API stays the same at every level (`with_files`,
`with_frozen_modules` and so on just have nothing to do), so an application builds against any of them.

The ESP32 firmware (`make flash LEVEL=minimal`), measured on the generic build and a TTGO T-Display:

| `LEVEL` | Interpreter code | App image | Interpreter in RAM | Stack for a top-level statement | Recursion until `RecursionError` |
|---------|-----------------:|----------:|-------------------:|--------------------------------:|--------------------------------:|
| `minimal` | 142.0 KB | 258 KB | 10.0 KB | 29 KB | 85 KB (6 calls) |
| `medium` | 218.8 KB (floats: about 60 KB of it) | 356 KB | 15.5 KB | 35 KB | 108 KB (8 calls) |
| `full` (default) | 231.2 KB + 13 KB frozen `machine.py`, `time.py` | 380 KB | 31.4 KB (96 function slots, 512 objects; before the function table moved out: 16 KB now) | 51.5 KB | 121.5 KB (8 calls) |

"Interpreter in RAM" is the REPL's stack frame, which holds the `Interpreter` struct; its tables shrink with the
level. Speed is the same at every level. Thonny, mpremote's file commands and the `machine` module need `full`.

### Connecting hardware (`HardwareBridge`)

Hardware functions come from a `HardwareBridge`. All its methods have defaults, so implement only what you need:

| Method | Purpose |
|--------|---------|
| `call(name, &[i64])` | Integer-only functions: the simplest option |
| `call_args(name, &[Arg])` | Functions that also take strings or bytes (`Arg::Int` / `Arg::Str` / `Arg::Bytes`; `arg.bytes()` accepts both). The default converts to integers and calls `call` |
| `call_bytes(name, &[Arg], out: &mut [u8]) -> usize` | Functions that **return bytes** (marked `.returning_bytes()` in the table): write into `out` (up to `MAX_BRIDGE_BYTES` = 512, less when the heap is fuller) and return the length. The script gets a `bytes` object. `call_module_bytes` is the same for modules |
| `functions() -> &[HwFn]` | Function table. When it's not empty, unknown names and wrong argument counts are rejected before your code runs, and `help()` lists the entries |
| `constants() -> &[(&str, i64)]` | Named constants scripts can read, such as `OUT` or `LED`. Variables with the same name take precedence |

```rust
use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Interpreter};

const FUNCTIONS: &[HwFn] = &[
    HwFn::new("pin_write", "pin, value", "Set an output pin"),
    HwFn::new("show", "text", "Show text on the LCD"),
];

struct MyBoard;

impl HardwareBridge for MyBoard {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        match name {
            "pin_write" => { /* set_pin(args[0].int()?, args[1].int()?) */ Ok(None) }
            "show" => { /* lcd_print(args[0].str()?) */ Ok(None) }
            _ => Err(Error::UnknownIdentifier),
        }
    }
    fn functions(&self) -> &[HwFn] { FUNCTIONS }
    fn constants(&self) -> &[(&'static str, i64)] { &[("LED", 2), ("HIGH", 1), ("LOW", 0)] }
}

// let mut vm = Interpreter::with_hardware(&mut uart, &mut MyBoard);
// vm.eval("pin_write(LED, HIGH)\nshow('ready')")
```

Return `Error::ValueError` for bad values (a pin that doesn't exist) and `Error::IoError` when the hardware fails
(an I2C device that doesn't answer).

```rust
const BUS: &[HwFn] = &[
    HwFn::with_args("bus_write", 2, 2, "addr, data", "Send bytes"),
    HwFn::with_args("bus_read", 2, 2, "addr, n", "Read n bytes").returning_bytes(),
];

impl HardwareBridge for MyBus {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        match name {
            "bus_write" => { let data: &[u8] = args[1].bytes()?; /* send(args[0].int()?, data) */ Ok(Some(data.len() as i64)) }
            _ => Err(Error::UnknownIdentifier),
        }
    }
    fn call_bytes(&mut self, name: &str, args: &[Arg<'_>], out: &mut [u8]) -> Result<usize, Error> {
        match name {
            "bus_read" => { let n = (args[1].int()? as usize).min(out.len()); /* receive(&mut out[..n]) */ Ok(n) }
            _ => Err(Error::UnknownIdentifier),
        }
    }
    fn functions(&self) -> &[HwFn] { BUS }
}
```

### Rich return values (floats, strings, tuples, lists, dicts)

`call` and `call_module` return an `i64`, `call_bytes` a `bytes`. A function marked `HwFn::returning_values()` can
return anything instead: the interpreter calls `HardwareBridge::call_values` with a `Returns` to fill, and builds the
Python objects from it. Nothing recorded is `None`; several values at the top level are a tuple.

```rust
const SENSOR: Module = Module {
    name: "sensor",
    doc: "A BME280-style sensor",
    functions: &[HwFn::new("read", "", "(°C, hPa, %)").returning_values()],
    constants: &[],
};

impl HardwareBridge for MyBoard {
    fn call_values(&mut self, module: Option<&str>, name: &str, args: &[Arg<'_>],
                   out: &mut Returns<'_>) -> Result<(), Error> {
        match (module, name) {
            (Some("sensor"), "read") => {
                let (t, p, h) = self.bme.read();   // -> sensor.read() == (21.37, 1013.2, 45.8)
                out.begin_tuple()?;
                out.float(t)?;
                out.float(p)?;
                out.float(h)?;
                out.end()
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }
    // ...
}
```

`Returns` has `none`, `bool`, `int`, `float` (in the build's precision), `str`, `bytes` (or `value(Ret::...)`), and
`begin_tuple` / `begin_list` / `begin_dict` ... `end` (keys and values alternate in a dict), nesting up to 8 deep.
It records the values in a scratch area at the top of the heap, above every object the arguments point to: string
arguments stay valid while the function runs, and nothing is allocated meanwhile. The interpreter then builds the
objects (long lists in chunks: a list of 300 tuples works with the 128-value stack). If the values don't fit the
heap's free memory (64 KB at most), the script gets a `MemoryError` it can catch; an unended container is a
`ValueError`, a list as a dict key a `TypeError`. `tests/returns.rs` shows all of it, and the next section is a
complete sensor module built on it.

### A sensor module in Rust (BME280 example)

[`examples/bme280.rs`](examples/bme280.rs) is a complete native module: a driver for Bosch's BME280 (temperature,
pressure and humidity over I2C) that scripts use with `import bme280`. It uses every kind of rich return value. On a
PC a simulated chip answers, loaded with the calibration and readings of the datasheet's worked example:

```
$ cargo run --example bme280
BME280 at 0x76 found at [118]
25.08 C  1006.53 hPa  43.9 %RH
dew point 11.9 C
['humidity', 'pressure', 'temperature'] True
raw (519888, 415148, 28000) T1 27504
no sensor at 0x77
```

```python
import bme280
t, p, h = bme280.read()     # (25.08, 1006.5325390625, 43.8564453125): °C, hPa, %RH as floats (a tuple)
bme280.read_dict()          # {'temperature': 25.08, 'pressure': 1006.5325390625, 'humidity': 43.8564453125}
bme280.info()               # {'chip': 'BME280', 'id': 96, 'address': 118, 'calibration': {'T1': 27504, ...}}
bme280.scan()               # [118]: the addresses (0x76, 0x77) where a BME280 answers (a list)
bme280.raw()                # (519888, 415148, 28000): the ADC values
bme280.init(0x77)           # the sensor at another address; OSError if nothing answers there
```

The file has four parts, in the order to copy them:

1. **The driver** (`Bme280`), written against a two-method `I2c` trait (`write_read`, `write`). It checks the chip ID,
   reads the calibration (including the two 12-bit humidity values that share register 0xE5), and measures in forced
   mode. It uses the datasheet's integer formulas, so it's exact without an FPU and in a `float32` build.
2. **The module table** (`BME280_MODULE`). Functions that return values are marked `.returning_values()`. `init`
   returns nothing, so it stays on `call_module`.
3. **The bridge** (`Board`). `call_values` turns a reading into Python values: `out.begin_tuple()`,
   `out.float(...)` three times, then `out.end()`. `info()` shows a dict inside a dict, and `scan()` a list. A missing
   sensor is `Error::IoError` (an `OSError` in the script) and a bad address is `Error::ValueError`.
4. **The simulated chip** (`SimulatedBme280`): a register file that answers at one address, for tests and the PC.

The driver math stays in Rust, and the script works with ready values; the dew point above is computed in Python from
them. `tests/bme280_example.rs` runs the example's script. It checks the driver against the datasheet's worked example
(25.08 °C, 100653.27 Pa), and against the datasheet's separate floating-point formulas over a range of readings
(−30…+60 °C, 300…1100 hPa, 0…100 %RH).

On a board, implement `I2c` with the HAL's bus (esp-hal's blocking `I2c`, as the firmware's `i2c_*` functions use),
add `BME280_MODULE` to the bridge's `modules()`, and handle `("bme280", ...)` in `call_module` / `call_values`:

```rust
use esp_hal::{i2c::master::I2c as HalI2c, Blocking};

struct Bus<'d>(HalI2c<'d, Blocking>);

impl I2c for Bus<'_> {
    fn write_read(&mut self, addr: u8, out: &[u8], into: &mut [u8]) -> Result<(), Nack> {
        self.0.write_read(addr, out, into).map_err(|_| Nack)
    }
    fn write(&mut self, addr: u8, data: &[u8]) -> Result<(), Nack> {
        self.0.write(addr, data).map_err(|_| Nack)
    }
}
```

### Native modules (`import`)

A bridge can also offer **modules**: groups of functions and constants written in Rust that scripts load with `import`,
the way MicroPython's `machine` or `time` work.

```rust
use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Module};

const LED_MODULE: Module = Module {
    name: "led",
    doc: "The onboard LED",
    functions: &[
        HwFn::new("on", "", "LED on"),
        HwFn::with_args("blink", 1, 2, "times, [ms]", "Blink the LED"),
    ],
    constants: &[("PIN", 2)],
};

impl HardwareBridge for MyBoard {
    fn modules(&self) -> &[Module] { &[LED_MODULE] }

    fn call_module(&mut self, module: &str, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        match (module, name) {
            ("led", "on") => { /* ... */ Ok(None) }
            ("led", "blink") => { let ms = args.get(1).map_or(Ok(200), |a| a.int())?; /* ... */ Ok(None) }
            _ => Err(Error::UnknownIdentifier),
        }
    }
}
```

```python
import led                  # binds the module to `led`; without import, `led` is unknown
led.blink(3, 100)
print(led.PIN, led)         # 2 <module 'led'>
from led import blink as b  # functions and constants can be imported by name
b(2)
help(led)                   # lists the module's functions and constants
```

* `call_module` always gets the module's real name, also when the script used `import led as l` or `from led import blink`.
* Argument counts are checked against the module's `HwFn` table before `call_module` runs.
* `import nope` and `from led import nope` raise `Error::ImportError`. `led.nope` raises `Error::AttributeError`.
* Modules and their functions are values: `f = led.on; f()` works, and `help()` lists the modules a bridge offers.
* In the RPN code, `led.blink(3)` becomes `[Ident(led), Int(3), CallAttr { blink, 1 }]`: the module is an ordinary
  value on the stack, so every item still holds at most one string (24 bytes per item).

### Your own modules (`.py` files)

When no native module has the name, `import sensors` runs `sensors.py` from the file system (`with_files`), like
MicroPython. Give the interpreter memory for module source code with `with_module_memory(&mut buf)`: the text is read
there once and stays (variables and functions point into it), so the buffer only fills up; the ESP32 firmware has 16 KB
and empties it at every soft reset.

```python
# sensors.py
LIMIT = 100
count = 0
def record(value):
    global count          # the module's `count`, not the main script's
    count += 1
    return 'high' if value > LIMIT else 'ok'
```

```python
import sensors
from sensors import record
print(record(150), sensors.count, sensors)   # high 1 <module 'sensors'>
sensors.LIMIT = 200                          # module attributes can be changed
```

* Each module has its own globals (a dict): its functions and classes see the module's names, not the main script's.
* A module runs once: later imports (also from other modules) give the same object.
* A missing file raises `ImportError`; a module that doesn't fit in the module memory raises `MemoryError`. An
  error while the module runs propagates, and the module isn't kept, so a fixed file can be imported again.

### Building a REPL

`vm.set_interactive(true)` makes top-level expression statements print their value, like Python's prompt
(`1 + 2` prints `3`, strings print in quotes, `None` prints nothing). `vm.output()` gives access to the `Output`,
so the prompt and echo can go to the same place as `print()`. `eval()` can be called again and again; variables and
functions stay defined. The source passed to `eval()` must stay alive as long as the interpreter, because variables
and functions point into it; the ESP32 REPL keeps every line in a fixed 32 KB arena for that reason.

## Running on real ESP32 hardware

The [`micropython-esp32/`](micropython-esp32) folder holds the firmware. It runs Python scripts on ESP32 (Xtensa) boards,
with a MicroPython-style hardware API: time, GPIO, ADC, PWM, I²C, a watchdog, and drawing on the TTGO's screen.
You pick the board with a **Cargo feature** and the script with **`SCRIPT=`**.

The REPL itself (the `>>>` prompt, MicroPython's raw REPL that `mpremote`, Thonny and `tools/mpy.py` use, and the
`#@` file commands) is in [`micropython-port/`](micropython-port), a crate without any chip code. A board implements its
`Port` trait (how bytes reach its console and leave it, the lowest stack address scripts may use, its name and
build) and hands over the memory for the sessions, its frozen modules and a flash file system. The ESP32 firmware is
one such board ([`src/repl.rs`](micropython-esp32/src/repl.rs)); `micropython-port/tests/repl.rs` drives the same REPL
on a PC through a mock board.

### Supported boards (`FEATURES`)

| Board | Cargo feature | Make command | Python `print()` goes to | Extra functions |
|-------|---------------|--------------|--------------------------|-----------------|
| Any ESP32 board (DevKit, WROOM, WROVER, ...) | *(none, default)* | `make flash` | USB/UART serial monitor | `led_on()`, `led_off()` (GPIO2) |
| LilyGO TTGO T-Display (ST7789 1.14" TFT) | `tft` | `make flash FEATURES=tft` | TFT screen **and** serial monitor | `cls`, `color`, `text`, `rect`, `backlight` |
| Any ESP32 + a VGA monitor (8 pins, 6 resistors) | `vga` | `make flash FEATURES=tft,vga` (TTGO), `make flash FEATURES=vga` | serial monitor (and the TFT) | the `vga` module: [VGA output](#vga-output-from-resistors-featuresvga) |
| ESP32-S3 boards, e.g. Seeed XIAO ESP32-S3 | `esp32s3` (chip) | `make flash CHIP=esp32s3` | the chip's own USB port (USB-Serial/JTAG) | `led_on()`, `led_off()` (GPIO21, the XIAO's user LED, lit when low) |
| ESP32-C3 boards (RISC-V), e.g. ESP32-C3 Super Mini | `esp32c3` (chip) | `make flash CHIP=esp32c3` | the chip's own USB port (USB-Serial/JTAG) | `led_on()`, `led_off()` (GPIO8, the Super Mini's blue LED, lit when low) |
| ESP32-C6 boards (RISC-V), pins as on the Seeed XIAO ESP32-C6. **EXPERIMENTAL**: not yet run on a board | `esp32c6` (chip) | `make flash CHIP=esp32c6` | the chip's own USB port (USB-Serial/JTAG) | `led_on()`, `led_off()` (GPIO15, the XIAO's user LED, lit when low) |

All builds share every function in [Hardware API](#hardware-api). Run `help()` from a script to list what your build has.
`FEATURES=wifi` and `LEVEL=...` work on every board (`make flash CHIP=esp32s3 FEATURES=wifi`). Add `THONNY=1` for
the REPL on the USB port (Thonny, mpremote, `tools/mpy.py`); without it the firmware is
[locked](#locked-firmware-no-repl-the-default): it only runs its program.

#### LilyGO TTGO T-Display (ESP32, `FEATURES=tft`)

Its USB-C port is a WCH CH9102 USB-to-serial chip on the ESP32's UART0 (espflash resets the chip into its
bootloader through the bridge's DTR and RTS lines):

```text
$ lsusb
Bus 001 Device 043: ID 1a86:55d4 QinHeng Electronics USB Single Serial
$ journalctl -k
usb 1-1: New USB device found, idVendor=1a86, idProduct=55d4, bcdDevice= 4.44
usb 1-1: Product: USB Single Serial
cdc_acm 1-1:1.0: ttyACM0: USB ACM device
$ lsusb -v -d 1a86:55d4                   # (excerpt)
  bcdUSB 1.10, bDeviceClass 2 Communications, bMaxPacketSize0 8, MaxPower 136mA, 2 interfaces:
  CDC (EP 3 IN, 16 bytes); CDC Data (EP 2 OUT, 32 bytes; EP 2 IN, 64 bytes): the console, /dev/ttyACM*
```

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True)</code> on the TTGO T-Display</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      xtensa
Byte Order:        Little Endian
CPU(s):            2
Vendor ID:         Espressif
Model name:        ESP32
CPU core:          Xtensa LX6
Revision:          v1.1
CPU MHz:           80
CPU max MHz:       240
Flags:             fpu wifi bt ble
Flash size:        16 MiB
SRAM size:         520 KiB
PSRAM size:        0 KiB
Stack size:        83 KiB
Python heap size:  32 KiB
Python heap free:  24 KiB
Wi-Fi heap size:   68 KiB
Wi-Fi heap free:   68 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             LilyGO TTGO T-Display
Firmware:          0.1.0
Commit:            d2add3b
Build:             full wifi tft
Uptime (ms):       4352
Reset cause:       power on
>>> machine.bench(True)
test at 80 MHz                              speed
native i32 add (Mop/s)                      49.22
native i32 mul (Mop/s)                      19.39
native i32 div (Mop/s)                       8.09
native i64 add (Mop/s)                      10.32
native i64 mul (Mop/s)                       8.89
native i64 div (Mop/s)                        0.6
native count leading zeros (Mop/s)          21.33
native f32 add (Mop/s)                      18.28
native f32 mul (Mop/s)                      18.28
native f32 div (Mop/s)                       0.46
native f32 sqrt (Mop/s)                      0.53
native f32 sin (Mop/s)                       0.07
native f64 add (Mop/s)                       1.62
native f64 mul (Mop/s)                       0.81
native f64 div (Mop/s)                       0.16
native f64 sqrt (Mop/s)                      0.16
native f64 sin (Mop/s)                       0.03
native RAM write (MiB/s)                    235.3
native RAM read (MiB/s)                      63.9
native RAM copy (MiB/s)                     118.7
native flash read, cached (MiB/s)            51.7
Python for loop (k/s)                        11.5
Python int math (x*3+i)%k (k/s)               8.1
Python float math y*a+b (k/s)                 8.7
Python function call (k/s)                    4.9
Python list append (k/s)                      6.5
Python dict set (k/s)                         4.1
Python str format (k/s)                       2.4
```

Captured 2026-11-28 (`make flash FEATURES=tft,wifi`, firmware d2add3b; the MAC address left out; it ran firmware 16
commits old before). The board has no user LED, so `bench()` skips the pin tests: `machine.bench(True, gpio=25)` adds
them (a free header pin): GPIO toggle 3.62 M/s through esp-hal, 9.7 M/s by register, reads 7.44 M/s; `pin_write`
2.9 k/s, `Pin.value` 0.9 k/s.

</details>

If the first characters of a line of output arrive garbled after a few seconds of silence (`X+�+ѥ���` instead of
`animation:`), that's Linux suspending the CH9102 after 2 s of no traffic (`power/control` is `auto`): it wakes on the
next byte, which it doesn't pass on cleanly. Measured with VGA on and off alike; lines 0.3 s apart never were. Keep it
awake: `echo on | sudo tee /sys/bus/usb/devices/<its bus path>/power/control` (the path: `lsusb -t`, or a udev rule with
`ATTR{idVendor}=="1a86", ATTR{idProduct}=="55d4", TEST=="power/control", ATTR{power/control}="on"`).

#### VGA output from resistors (`FEATURES=vga`)

A VGA monitor (or a VGA-to-HDMI adapter) on 8 GPIO pins and 6 resistors: the `vga` module draws a 320x240, 64-colour
picture, sent as 640x480 at 60 Hz, the TTGO's TFT can be mirrored onto it, and
[`scripts/vga_screen_demo.py`](micropython-esp32/scripts/vga_screen_demo.py) shows what a UI can look like. On the
ESP32 (the TTGO, or any ESP32 board: `make flash FEATURES=vga`); not with Wi-Fi in the same build (below).

```text
ESP32 pin          resistor          VGA connector (DB15)
GPIO25 (R hi) ──── 470 Ω ───┐
GPIO26 (R lo) ──── 1 kΩ ────┴─────── pin 1  red
GPIO27 (G hi) ──── 470 Ω ───┐
GPIO32 (G lo) ──── 1 kΩ ────┴─────── pin 2  green
GPIO33 (B hi) ──── 470 Ω ───┐
GPIO13 (B lo) ──── 1 kΩ ────┴─────── pin 3  blue
GPIO17 ─────────── (100 Ω) ───────── pin 13 HSYNC
GPIO15 ─────────── (100 Ω) ───────── pin 14 VSYNC
GND ──────────────────────────────── pins 5, 6, 7, 8, 10
```

Into the monitor's 75 Ω each colour gets 0, 0.23, 0.45 or 0.63 V (VGA: 0-0.7 V). With only the "hi" pins wired (270 Ω
each) there are 8 colours: the same firmware, colours round to their high bits.

```python
import vga
vga.init()                                        # starts the output (it keeps running over soft resets)
vga.fill(vga.BLACK)
vga.fill_rect(10, 10, 120, 40, vga.rgb(0, 128, 255))
vga.font(2); vga.text(20, 22, 'Hello, VGA', vga.WHITE)
vga.line(0, 0, 319, 239, vga.YELLOW); vga.fill_circle(160, 120, 40, vga.RED)
vga.wait_vsync()                                  # the start of the vertical blank: draw without tearing
vga.mirror(True)                                  # the TTGO: everything the TFT shows, also on VGA
```

The drawing functions are the TTGO `display` module's (RGB565 colours, the same fonts, `-1` for a transparent text
background), so scripts move between the screens: `fill`, `pixel`, `get_pixel`, `line`, `hline`, `vline`, `rect`,
`fill_rect`, `circle`, `fill_circle`, `triangle`, `fill_triangle`, `text`, `number`, `font`, `text_width`,
`number_width`, `font_height`, `rgb`, `scroll`, `blit` (big-endian RGB565 bytes) and `row` (a row's pixels, for
screenshots); the board adds `init`, `deinit`, `mirror`, `wait_vsync`, `scanline`, `bars` (a test picture) and
`probe`. The drawing part is board-independent, in [`micropython-port/src/vga.rs`](micropython-port/src/vga.rs) (an
embedded-graphics canvas, tested on the PC), so other chips only add their output.

How it works ([`src/vga.rs`](micropython-esp32/src/vga.rs)): I2S1 in its 8-bit parallel (LCD) mode sends one byte per
pixel by DMA, from a ring of 1005 descriptors that never ends: each framebuffer row twice (480 lines), a shared tail
per line (border, front porch, HSYNC, back porch) and 45 blank and VSYNC lines. The syncs are two bits of every byte,
so they line up with the pixels exactly, and the CPU isn't involved. The pixel clock is 160 MHz / 12 = 13.333 MHz: an
integer divider (esp-hal's would be fractional for that rate, and jitter), 424 clocks a line.

Measured on the TTGO, without a monitor: `vga.probe(pin, ms)` reads back a pin's pad (its input switched on) while I2S
drives it:

| Signal | Measured | Expected |
|---|---|---|
| HSYNC (GPIO17) | 31 448 pulses/s, high 87.7 % | 13.333 MHz / 424 = 31 446 Hz, (424 - 52) / 424 = 87.7 % |
| VSYNC (GPIO15) | 60 pulses/s, high 99.6 % | 59.9 Hz, 523 / 525 = 99.6 % |
| Each colour pin, 8 colour bars (`vga.bars()`) | high 34.4-34.5 %, 114 989 / 57 496 / 28 748 falls/s (R / G / B) | 160 of 424 clocks on 480 of 525 lines = 34.5 %; 4 / 2 / 1 per line |

Drawing at 80 MHz: `fill` 1.2 ms, a quarter-screen `fill_rect` 1.3 ms, a filled circle of radius 60 1.8 ms, the
diagonal line 0.8 ms; `wait_vsync()` every 16.74 ms; the demo's 6 bouncing balls at 58 frames/s. The timing stays
exact while drawing. The serial output stays clean (900 lines checked with VGA off, on and drawing).

Screenshots of the demo, from the framebuffer
([`tools/vga_snapshot.py`](micropython-esp32/tools/vga_snapshot.py) `shot.png --scale 2` reads `vga.row()` over the
serial port, so no monitor is needed):

| | | |
|---|---|---|
| ![64 colours](docs/vga/palette.png) | ![Dashboard](docs/vga/dashboard.png) | ![Widgets](docs/vga/widgets.png) |
| ![Charts](docs/vga/charts.png) | ![Shapes and fonts](docs/vga/shapes.png) | ![Animation](docs/vga/balls.png) |
| ![The TFT mirrored](docs/vga/mirror.png) | | |

Limits and what's next:

* Not tested on a monitor yet: the signal's timing and pixels are measured (above), and the picture is checked from
  the framebuffer. What a screen will show next: through a VGA-to-HDMI adapter and an HDMI grabber, compared with
  these screenshots (including I2S's byte order: bytes go out swapped in 16-bit halves, which the framebuffer
  accounts for).
* No Wi-Fi in a VGA build: the framebuffer and descriptors leave the ESP32's stack at 74 KB, Wi-Fi's heap and driver
  would leave 52 KB, and that build overflowed it while booting; the build refuses the combination. The ESP32-S3 with
  PSRAM (its LCD peripheral makes the syncs itself) is the board for both; then the nRF52840 (monochrome over SPI, PWM
  for HSYNC) and the MG24.
* The 8 pins are the VGA's while it runs (`Pin(25)` is refused); `vga.deinit()` gives them back.

#### Seeed XIAO MG24 (Silicon Labs EFR32MG24, Arm Cortex-M33): in progress

The first board outside the ESP32 family, in [`micropython-mg24/`](micropython-mg24): its own firmware on
`micropython-port`, built with stable Rust (no Docker) and flashed with [probe-rs](https://probe.rs) through the
board's own CMSIS-DAP debugger on its USB-C port (no BOOT button):

```bash
rustup target add thumbv8m.main-none-eabihf
cargo install probe-rs-tools --locked
cd micropython-mg24
make flash                     # build, flash, reset (LEVEL=..., FLOAT=64 as for the ESP32 boards)
make size                      # flash and RAM use
../micropython-esp32/tools/mpy.py run myscript.py   # the same tools as the ESP32 boards (mpy.py, mpremote)
```

The USB-C port is the board's SAMD11, a CMSIS-DAP debugger and a USB-serial bridge to the MG24's USART0 in one:

```text
$ lsusb
Bus 001 Device 040: ID 2886:0062 Seeed Studio Seeed Studio XIAO MG24 (Sense) CMSIS-DAP
$ journalctl -k
usb 1-4: New USB device found, idVendor=2886, idProduct=0062, bcdDevice= 1.00
usb 1-4: Product: Seeed Studio XIAO MG24 (Sense) CMSIS-DAP
usb 1-4: Manufacturer: Seeed Studio
hid-generic 0003:2886:0062.001B: input,hidraw1: USB HID v1.11 Device [Seeed Studio XIAO MG24 (Sense) CMSIS-DAP]
cdc_acm 1-4:1.2: ttyACM1: USB ACM device
$ lsusb -v -d 2886:0062                   # (excerpt)
  bcdUSB 2.10, bDeviceClass 239 Miscellaneous Device, MaxPower 500mA, 4 interfaces:
  HID "CMSIS-DAP v1 Adapter" (EP 1 IN, EP 2 OUT); vendor-specific CMSIS-DAP v2 (EP 3 OUT, EP 4 IN);
  CDC (EP 5 IN); CDC Data (EP 6 IN, EP 7 OUT): the console, /dev/ttyACM*
```

What works now:

* The REPL and raw REPL on the USB serial port (USART0 at 115200, bytes received by interrupt, Ctrl-C stops a
  script or a sleep), 32-bit floats (the FPU's precision; `FLOAT=64` computes in software), a 64 KB heap and about
  115 KB of stack (a stack overflow faults, MSPLIM, instead of overwriting memory; a fault prints what it was).
* `machine` and `time`: the same functions and frozen modules as the ESP32 boards, so scripts move between them:
  `Pin` (in, out, pull-up/-down, open drain), `I2C` on any two free pins (10-400 kHz), `ADC` (12 bits, any
  free pin, 0 V to AVDD; millivolts calibrated against the chip's 1.21 V bandgap), `PWM` (12 pins, up to 4
  frequencies at once), `UART(1)` (EUSART1, 8N1 on any two free pins; received bytes buffered by interrupt), `SPI`
  (EUSART0, modes 0-3, on port A/B pins: pass `sck=Pin(D8), mosi=Pin(D10), miso=Pin(D9)`, as `machine.SPI()`'s
  default pins are the ESP32's), `RTC`,
  `time.ticks_*`/`sleep*`/`time()`/`gmtime()`/`mktime()`, `unique_id()` (the chip's EUI-64), `reset()`,
  `reset_cause()`, `freq()`, `lscpu()`, `bench()`, `Pin.irq()` (12 lines: pin number `n` uses line `n`, so PA3
  and PC3 can't both have one), `Timer` (ids 0-3 and -1) and `WDT` (up to 262 s; sleeps feed it).
* Pins are `port * 16 + pin` (PA0 = 0, PB0 = 16, PC0 = 32, PD0 = 48), and the XIAO's labels are constants: `D0`-`D18`,
  `LED` (PA7, the orange LED, lit when low). Refused with `ValueError`: the debugger's SWD pins (PA1, PA2), the external
  flash's chip select (PA6), the console (PA8/PA9, shared with the D12/D11 pads), the antenna switch (PB4, PB5) and
  battery control/sense (PD3, PD4). `machine.I2C()` without pins uses D4 (SDA) and D5 (SCL).
* Files in the chip's own flash: the same file system as the ESP32 boards (30 files of up to 32 KB) in the 960 KB
  above the firmware (`memory/mg24.x` keeps the firmware to 576 KB: a bigger one fails to link instead of overwriting
  files). `tools/mpy.py save`/`put`/`get`/`ls`/`rm`, `mpremote fs`, `main.py` at boot, `open()`, `os`, `import` of
  `.py` files. A 32 KB file goes up in 6.7 s (the serial link), 25 files are written in 2.7 s. The flash can't be
  read while a page is erased, so the erase/write loops, the interrupt handlers and the vector table run from RAM:
  the console keeps every byte typed meanwhile.
* The clocks: the 39 MHz crystal (tuning capacitance 120) runs the timers and the UART/SPI, so time is as accurate as
  the crystal: +7 ppm against an NTP-synchronised PC over 10 minutes (under a second a day). The CPU runs at 78 MHz,
  the chip's maximum: the DPLL locks the RC oscillator (in its 80 MHz band) to the crystal, PCLK is halved to 39 MHz.
  If the DPLL doesn't lock the CPU stays on the crystal at 39 MHz; if the crystal doesn't start, everything stays on
  the RC oscillator at 38 MHz. `lscpu()` says which (`Clock source`).
* A pin has one job at a time, as on MicroPython: giving it a new one (`Pin`, `PWM`, a bus) takes it from the bus or
  PWM output that had it, and a soft reset releases every bus and PWM output.

`machine.bench()` at 78 MHz: 56.7 M i32 adds/s, 36.7 M f32 multiplies/s (hardware FPU), 130 MiB/s RAM writes,
7.6 M GPIO toggles/s; Python for loops 11.3 k/s, function calls 4.8 k/s (twice the 38 MHz figures); every test,
next to the other boards: [the boards side by side](#the-boards-side-by-side-machinebench).

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True)</code> on the XIAO MG24</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      armv8-m.main
Byte Order:        Little Endian
CPU(s):            1
Vendor ID:         Silicon Labs
Model name:        EFR32MG24B220F1536IM48
CPU core:          Arm Cortex-M33
Revision:          v1.1
CPU MHz:           78
CPU max MHz:       78
Clock source:      78 MHz: DPLL locked to the 39 MHz crystal
Flags:             fpu dsp trustzone ble 802.15.4
Flash size:        1536 KiB
SRAM size:         256 KiB
PSRAM size:        0 KiB
Stack size:        112 KiB
Python heap size:  64 KiB
Python heap free:  55 KiB
MAC address:       xx:xx:xx:xx:xx:xx:xx:xx
Board:             Seeed XIAO MG24 (Sense)
Firmware:          0.1.0
Commit:            3d8ffc4
Build:             full float32
Uptime (ms):       214818
Reset cause:       power on
Console bytes lost: 0
>>> machine.bench(True)
test at 78 MHz                              speed
native i32 add (Mop/s)                      56.73
native i32 mul (Mop/s)                      22.29
native i32 div (Mop/s)                       7.34
native i64 add (Mop/s)                      32.84
native i64 mul (Mop/s)                      17.33
native i64 div (Mop/s)                       0.27
native count leading zeros (Mop/s)          22.29
native f32 add (Mop/s)                       39.0
native f32 mul (Mop/s)                      36.71
native f32 div (Mop/s)                        5.2
native f32 sqrt (Mop/s)                      0.71
native f32 sin (Mop/s)                       0.04
native f64 add (Mop/s)                       0.52
native f64 mul (Mop/s)                        0.6
native f64 div (Mop/s)                       0.43
native f64 sqrt (Mop/s)                      0.16
native f64 sin (Mop/s)                       0.02
native RAM write (MiB/s)                    129.9
native RAM read (MiB/s)                     117.7
native RAM copy (MiB/s)                      75.9
native flash read, cached (MiB/s)            60.9
native GPIO toggle, esp-hal (M/s)            7.61
native GPIO toggle, register (M/s)           7.61
native GPIO read, register (M/s)             6.37
Python for loop (k/s)                        11.3
Python int math (x*3+i)%k (k/s)               7.6
Python float math y*a+b (k/s)                 8.4
Python function call (k/s)                    4.8
Python list append (k/s)                      7.0
Python dict set (k/s)                         4.4
Python str format (k/s)                       4.1
Python pin_write (k/s)                        3.7
Python Pin.value (k/s)                        1.1
```

Captured 2026-11-28 (firmware 3d8ffc4; the MAC address, the chip's EUI-64, left out). A second run the same day gave the same figures. "esp-hal" in a test's name is the shared `machine.py`'s label: here it's the board's own pin function (`pin_toggle`).

</details>

Not every peripheral reaches every port on this chip: TIMER2/4 and EUSART0 only ports A and B, TIMER3 and I2C1 only
C and D. The firmware picks what reaches the pins: an I²C bus on two port C/D pins (D0-D7, D18; the default D4/D5) is
I2C1, any other I2C0 (which runs from PCLK / 2); PWM on port C/D has TIMER1 and TIMER3 (6 pins, 2 frequencies), on
port A/B (D8-D17) TIMER1, TIMER2 and TIMER4.

The Sense's motion sensor (an LSM6DS3TR-C accelerometer and gyroscope; I2C0 on PB2/PB3, the D13/D14 pads, powered
from PD5) is the native module `imu`, set up on first use (its own I2C bus, next to `machine.I2C`'s):

```python
import imu
ax, ay, az, gx, gy, gz = imu.read()   # g (+-2 g) and degrees per second (+-250): 0.8 ms
imu.accel(), imu.gyro()               # (x, y, z) of one of them
imu.temperature()                     # degrees C
```

Lying still on a desk: (0.31, -0.01, 0.98) g, |g| = 1.03, the gyroscope's zero offset about (0.5, -2.5, -0.7) dps
(the datasheet allows +-10).

The Sense's microphone is analog, not I²C, SPI or PDM: an MSM381ACT001 MEMS microphone with an amplifier, its output on
PC9 (a 0.57 V bias), powered from PC8. It's the native module `mic`, a driver for any analog microphone (MAX4466,
MAX9814, SPW2430 boards, ...) on any ADC pin; the chip-independent part is in `micropython-port` (`mic.rs`, tested on
a simulated microphone), the board gives it timed ADC sampling (IADC0's own timer, on the crystal: no jitter, the
rate exact to the measurement's ppm):

```python
import mic
mic.init()                          # the Sense's: PC9, power PC8, 16 kHz (or mic.init(pin, power, rate))
pcm = mic.record(8000)              # 0.5 s: bytes, signed 16-bit LE, bias removed (12 bits scaled to 16)
pcm = mic.record(8000, 8)           # ... times 8 (quiet sounds; clipped at +-32767)
open('a.wav', 'wb').write(mic.wav(8000, 8))   # a WAV file; tools/mpy.py get a.wav
rms, peak, dc = mic.level(100)      # 100 ms in mV, no buffer: a sound level meter
mic.raw(64); mic.rate(); mic.off()  # the ADC values; the real rate (39 MHz / whole cycles); power off
```

Rates 1-48 kHz (16 kHz: 15 996.7 Hz). A recording needs twice its size in the heap (it's recorded in place, then
becomes a `bytes`): up to about 14 000 samples (0.9 s at 16 kHz, 1.75 s at 8 kHz). After power-on the bias settles in
about 250 ms (the first call waits). A quiet room: about 7 mV rms.

What's left: low-power sleep modes (EM2/EM4). Not planned: Bluetooth, Thread and Zigbee (they need Silicon Labs'
closed C stacks).

#### nice!nano v2 / SuperMini nRF52840 (Nordic nRF52840, Arm Cortex-M4F): in progress

nRF52840 boards with the Adafruit nRF52 UF2 bootloader, in [`micropython-nrf52/`](micropython-nrf52): stable Rust, no
probe; flashing is a copy of a UF2 file to the bootloader's USB drive. The board here was sold as a "XIAO nRF52840
Sense" but is a nice!nano v2 clone (SuperMini; Pro Micro pins, no buttons, no sensors). Its bootloader says so:

```text
$ lsusb                                   # in the bootloader (RST shorted to GND twice)
Bus 001 Device 050: ID 239a:00b3 Nice Keyboards nice!nano
$ cat /media/$USER/NICENANO/INFO_UF2.TXT
UF2 Bootloader 0.6.0 lib/nrfx (v2.0.0) lib/tinyusb (0.10.1-41-gdf0cda2d) lib/uf2 (remotes/origin/configupdate-9-gadbb8c7)
Model: nice!nano
Board-ID: nRF52840-nicenano
SoftDevice: S140 version 6.1.1
Date: Jun 19 2021

$ lsusb                                   # running micropython-rs
Bus 001 Device 019: ID 1209:0001 Generic pid.codes Test PID
$ journalctl -k                           # (the serial number is the chip's FICR.DEVICEID)
usb 1-1: New USB device found, idVendor=1209, idProduct=0001, bcdDevice= 0.10
usb 1-1: Product: micropython-rs nRF52840
usb 1-1: Manufacturer: micropython-rs
cdc_acm 1-1:1.0: ttyACM0: USB ACM device
$ lsusb -v -d 1209:0001                   # (excerpt)
  bcdUSB 2.10, bDeviceClass 2 Communications, bMaxPacketSize0 64, MaxPower 100mA
  interface 0: CDC (EP 1 IN, interrupt, 8 bytes); interface 1: CDC Data (EP 2 IN, EP 1 OUT, bulk, 64 bytes)
```

`1209:0001` is pid.codes' test ID (development and private use; a product would get its own PID).

```bash
rustup target add thumbv7em-none-eabihf
cd micropython-nrf52
make flash        # build, convert to UF2 (tools/uf2.py), restart the board into its bootloader, copy, wait for the port
../micropython-esp32/tools/mpy.py run myscript.py   # the same tools as the other boards (mpy.py, mpremote)
```

* The flash keeps the bootloader's layout: MBR and the SoftDevice (Nordic's Bluetooth stack, kept, not used) below
  0x26000, this firmware from 0x26000 (512 KB), the file system up to 0xF4000, the bootloader above (never written).
* `make flash` restarts a running board into the bootloader with the "1200-baud touch" (the port opened at 1200 baud
  and closed; `bootloader()` does the same from a script). The first time, short RST to GND twice quickly.
* The console is the chip's own USB (CDC-ACM). Output goes out only while a terminal has the port open, as on
  MicroPython's USB ports: press Enter for a prompt.
* No debug probe, so the firmware keeps a **flight recorder**: short marks (boot stages, USB states, crashes) in a 4
  KB page of its own flash, which the bootloader's drive reads back (`python3 tools/diag.py` after RST twice). A crash
  is also printed at the next boot. If a PC starts enumerating the board but it isn't configured within 20 s, it
  restarts into the bootloader by itself (a USB charger never starts enumerating, so a board on one keeps running).
* `lscpu()`: nRF52840-AAD0, 64 MHz, timers on the 32 MHz crystal, 1 MiB flash, 256 KiB RAM, 109 KiB stack, 64 KiB
  Python heap, the SoftDevice found in flash (S140 6.1.1), the NFC pins (D10, D16) as GPIO.
* **Files** (`open`, `os`, `main.py` at boot, `mpy.py save/put/get/ls`): the flat file system of the other boards in
  0xA6000-0xF4000, 9 files of up to 32 KB. A UF2 file doesn't cover that part of the flash, so the files stay over
  `make flash`. The NVMC erases a 4 KB page in about 85 ms with the CPU stalled (it runs from that flash): saving a
  file holds USB up that long. The firmware reads the bootloader's address from the UICR first and mounts no files if
  it starts inside the region (a board laid out otherwise). On the board: `main.py` ran after a reset, files kept over
  a reflash, a 32704-byte file put and read back unchanged (4 s), the hardware tests' `files` part passes.
* **UART** (`machine.UART(1, baudrate, tx=Pin(..), rx=Pin(..))`, the ESP32's `uart_*` functions): UART0 on any two
  pins, 1200 baud to 1 Mbaud, 8N1. Received bytes go into a 1 KB ring from the UART's interrupt (its own buffer holds
  6), so a script busy elsewhere loses nothing until the ring is full. TX and RX may be one pin (a loopback, no wire):
  on the board 50 bytes came back at every speed from 1200 baud to 1 Mbaud, 1000 bytes were kept over a 50 ms sleep.
  `UART.read(n)` reads past 512 bytes now (the firmware gives 512 per call; on the ESP32 too).
* **Bluetooth scanning** (`import bluetooth`: the ESP32's frozen module, MicroPython's `BLE().gap_scan()` with
  `_IRQ_SCAN_RESULT` / `_IRQ_SCAN_DONE`), on the chip's own radio without the SoftDevice (`src/ble.rs`): the RADIO in
  BLE 1 Mbit mode on the advertising channels 37, 38 and 39, moved on by TIMER2 every `interval_us` and listening
  `window_us` of it. Reports go into a queue of 32 from the radio's interrupt; the script's `irq` handler gets them
  between statements and while it sleeps, as on the ESP32. A device is reported again when its data changes (a new
  reading), else once per scan; `ble_stats()` gives a scan's packets, CRC errors, requests, responses, late and
  dropped. Active scans (`active=True`) send a SCAN_REQ 150 us after an ADV_IND / ADV_SCAN_IND (the radio's TIFS and
  shortcuts: the end of each received packet starts the transmitter, and the interrupt either fills in the address or
  stops it; the transmitter's buffer is the request's from the start of each receive, so a late interrupt never sends
  the received packet back), and the SCAN_RSP comes in as adv_type 4. A file written meanwhile pauses the scan for the
  flash erase (the CPU stalls up to 85 ms). Not yet: connections (GATT).

  On the board, with Xiaomi and Govee devices around: a passive scan of 5 s heard 8 devices (95 packets); an active
  one of 10 s 9 devices, 7 of the 8 scannable ones answered (`LYWSD03MMC`, `ATC_E97699`, `Govee_H6199_6C81`). Found
  on the way: the radio keeps the TIFS only with its default ramp-up (140 us); with the fast one (40 us) the requests
  went out about 100 us early and 1 in 100 was answered. A scan of 3 s is in the hardware tests (`modules`).

* **Bluetooth advertising** (`gap_advertise(interval_us, adv_data)`, as on the ESP32): ADV_NONCONN_IND every
  `interval_us` (100 ms at the most often) plus the spec's random 0-10 ms, from TIMER3; each event sends on 37, 38 and
  39 (about 1.5 ms, fast ramp-up) and pauses a scan meanwhile, so the board scans and advertises at once. No scan
  responses or connections. `ble_adv_address(addr)` sets the address it advertises from (a random static one: the top
  two bits are set; `b''`: the chip's). On the board, scanning actively at the same time: the TTGO heard each change of
  the data within one 4 s scan, and the scan went on (404 packets, 7 responses in 20 s).

  **A thermometer relay**, [`scripts/ble_relay.py`](micropython-nrf52/scripts/ble_relay.py): the nice!nano repeats the
  readings of the thermometers around for a TTGO too far from them, see
  [Two boards together](#two-boards-together-a-ble-thermometer-relay-nicenano--ttgo). It also sends them as JSON lines, one per new
  reading, on USB (for a PC) and on the UART (TX D1, RX D0), one line per `?`.

Found while bringing up USB (each with the flight recorder; the last one by sampling the program counter from a
higher-priority timer):

* The USB regulator's "ready" bit (USBREGSTATUS bit 1) only comes once the USB peripheral is enabled: waiting for it
  first meant no USB at all.
* Enumeration needs the 32 MHz crystal running (the RC oscillator is up to 1.5 % off, USB allows 0.25 %): without
  waiting for it, `device descriptor read/64, error -71`.
* The bootloader's USB session leaves endpoint status bits set (EPSTATUS 0x90009): nrf-usbd's bus reset doesn't
  clear them, and every reply on endpoint 0 was `WouldBlock`, so the PC's first request was never answered (`error
  -110`). The firmware clears them at each bus reset.
* SysTick, which ran the USB stack, is clocked by the CPU clock, which stops while the CPU sleeps (WFI): a REPL
  waiting for input stopped USB until the board hung. A peripheral timer (TIMER1) runs it now.

Checked on the board: the 13 REPL checks, typing (10 lines, nothing lost), Ctrl-C, paste mode, `mpy.py` exec/run, 3
minutes idle, 10 resets in a row and repeated `make flash` without touching the board, `sleep(1.5)` = 1501 ms, pins
(output read back, pull-up, P0.18 RST refused).

`machine.bench()` at 64 MHz: 46 M i32 adds/s, 29.7 M f32 multiplies/s, 86 MiB/s RAM writes, 14.2 M GPIO
toggles/s; Python for loops 7.6 k/s: [the boards side by side](#the-boards-side-by-side-machinebench).

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True)</code> on the nRF52840 (nice!nano)</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      armv7e-m
Byte Order:        Little Endian
CPU(s):            1
Vendor ID:         Nordic Semiconductor
Model name:        nRF52840-AAD0
CPU core:          Arm Cortex-M4F
CPU MHz:           64
CPU max MHz:       64
Clock source:      64 MHz; timers on the 32 MHz crystal (HFXO)
Flags:             fpu dsp ble 802.15.4 usb nfc
Flash size:        1 MiB
SRAM size:         256 KiB
PSRAM size:        0 KiB
Stack size:        110 KiB
Python heap size:  64 KiB
Python heap free:  55 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             nice!nano v2 (SuperMini nRF52840)
SoftDevice:        S140 6.1.1 (kept, not used)
NFC pins (D10, D16): GPIO
Firmware:          0.1.0
Commit:            cf60064
Build:             full float32
Uptime (ms):       374342
Reset cause:       soft reset
Console bytes lost: 342
>>> machine.bench(True)
test at 64 MHz                              speed
native i32 add (Mop/s)                       46.0
native i32 mul (Mop/s)                      24.09
native i32 div (Mop/s)                       6.02
native i64 add (Mop/s)                      26.64
native i64 mul (Mop/s)                      13.67
native i64 div (Mop/s)                       0.22
native count leading zeros (Mop/s)          18.07
native f32 add (Mop/s)                      24.25
native f32 mul (Mop/s)                      29.77
native f32 div (Mop/s)                       4.22
native f32 sqrt (Mop/s)                      0.64
native f32 sin (Mop/s)                       0.03
native f64 add (Mop/s)                       0.36
native f64 mul (Mop/s)                       0.45
native f64 div (Mop/s)                       0.33
native f64 sqrt (Mop/s)                      0.12
native f64 sin (Mop/s)                       0.01
native RAM write (MiB/s)                     86.2
native RAM read (MiB/s)                      76.4
native RAM copy (MiB/s)                      58.0
native flash read, cached (MiB/s)            62.1
native GPIO toggle, esp-hal (M/s)            8.03
native GPIO toggle, register (M/s)          14.46
native GPIO read, register (M/s)            12.05
Python for loop (k/s)                         7.6
Python int math (x*3+i)%k (k/s)               5.2
Python float math y*a+b (k/s)                 5.8
Python function call (k/s)                    3.3
Python list append (k/s)                      5.0
Python dict set (k/s)                         3.0
Python str format (k/s)                       2.8
Python pin_write (k/s)                        2.6
Python Pin.value (k/s)                        0.8
```

Captured 2026-11-28 (firmware cf60064; the MAC address, the chip's Bluetooth address, left out). Another run the same day agreed within 1 %, but for f32 add (26.76 then 24.25 Mop/s). "Console bytes lost" counts output dropped while no terminal had the USB port open (the boot banner). "esp-hal" in a test's name is the shared `machine.py`'s label: here it's the board's own pin function (`pin_toggle`).

</details>

Next: files in the internal flash, then I2C, SPI, UART, PWM, ADC, `Pin.irq`, `Timer`, `WDT` (it can't be stopped
once started on this chip) and the `mic` module on this chip's ADC.

#### NodeMCU V3 (ESP8266EX, Xtensa LX106): in progress

The ESP8266, in [`micropython-esp8266/`](micropython-esp8266). esp-hal and espflash don't support it any more, so the
firmware is a Rust static library linked into an app of Espressif's ESP8266_RTOS_SDK v3.4 (FreeRTOS): the SDK starts
the interpreter in a FreeRTOS task and gives it the hardware as small C functions (`sdk/main/main.c`, `hw.c`,
`wifi.c`), the REPL is `micropython-port`'s, and `machine` and `time` are micropython-esp32's frozen modules on the
same function names. A Docker image has the toolchains: the Rust ESP toolchain (target `xtensa-esp8266-none-elf`,
`build-std` core), Espressif's LX106 GCC 8.4 and the SDK; esptool.py flashes over the board's CH340.

```text
$ lsusb
Bus xxx Device xxx: ID 1a86:7523 QinHeng Electronics HL-340 USB-Serial adapter
$ journalctl -k
ch341 1-2:1.0: ch341-uart converter detected
usb 1-2: ch341-uart converter now attached to ttyUSB0
```

```bash
cd micropython-esp8266
make image                 # the Docker image, once (about 3.7 GB)
make flash                 # build and flash (PORT=/dev/ttyUSB0); the console is 115200 8N1
make flash FEATURES=wifi   # the experimental Wi-Fi build (below)
../micropython-esp32/tools/mpy.py --port /dev/ttyUSB0 run myscript.py   # the same tools as the other boards
```

Before the first flash, keep the board's old firmware: `esptool.py read_flash 0 0x400000 backup.bin`
(`write_flash 0 backup.bin` puts it back).

| NodeMCU | D0 | D1 | D2 | D3 | D4 | D5 | D6 | D7 | D8 | A0 |
|---|---|---|---|---|---|---|---|---|---|---|
| GPIO | 16 | 5 | 4 | 0 | 2 | 14 | 12 | 13 | 15 | ADC (`ADC(0)`, `adc_read(0)`) |

`machine.D1` etc. name them; I2C defaults to D2 (SDA) and D1 (SCL), SPI(1) to D5, D7, D6 (SCK, MOSI, MISO). GPIO1 and
3 (the console) and 6-11 (the flash) are refused (`ValueError`). What's different from the other boards:

* GPIO0-15 have pull-ups, no pull-downs; GPIO16 (D0) only a pull-down, no open drain, no interrupt.
* A0 is the only ADC input: 10 bits for 0-1.0 V at the chip (`adc_mv` reports the chip's millivolts, `adc_vref()`
  1000); NodeMCU boards divide A0 by 3.2 in front of it (0-3.2 V there).
* PWM: the SDK's (software, on a timer): up to 8 pins, one frequency for all (10 Hz-50 kHz).
* SPI is in software on any pins (MicroPython's `SoftSPI`); I2C is the SDK's (bit-banged, about 100 kHz).
* UART1 only transmits, on GPIO2 (D4, the LED): `UART(1, 115200, tx=2, rx=-1)`. UART0 is the REPL.
* Files: the core library's flat file system on a 1 MB partition of the 4 MB flash (`sdk/partitions.csv`: 32 files
  of up to 32 KB); `main.py` runs at boot, `mpy.py put` of 27 KB takes 5.7 s.
* The watchdog: the SDK feeds the hardware one from FreeRTOS's idle task, which a busy script starves; the console's
  reader task feeds it instead, and stops when a script's `WDT` isn't fed in time (then `reset_cause()` is
  `WDT_RESET`). `machine.reset()` leaves a word in RTC memory, so the next boot reports `SOFT_RESET` (the chip
  records `esp_restart()` as a reset-pin reset).

Memory is what this chip is short of: 96 KB of data RAM (DRAM) and the instruction RAM left over from the code, about
20 KB that takes only 32-bit accesses. The interpreter (15 KB) lives on its task's 52 KB stack, which allows four
nested Python calls (a call costs 4-6 KB of stack here; `RecursionError` beyond, with an 8 KB margin); the object heap
(20 KB) is in IRAM, where the SDK's LoadStoreError handler completes byte and 16-bit accesses (measured: no slower
than a heap in DRAM). 80 function slots fit (`import machine` and `time` take 54); about 6 KB of DRAM stays free.

Found while bringing it up:

* Starting a session took two extra copies of the interpreter's memory on the stack: `new_interpreter` returned the
  struct (a copy of its 15-27 KB, on every board) and `from_parts` built its arrays in 8.6 KB of temporaries. On the
  ESP8266 that overflowed a 24 KB stack into the task's control block (a crash in FreeRTOS's lists later). Both are
  gone for every board (`repl::run` builds the struct in place, the arrays come from constants).
* A function kept a 96-byte copy of the parser and eight `&str` names: 200 bytes each, and `import machine` needs 54
  of them. They now keep where their body starts and the names as offsets (116 bytes): every board saves 8 KB.
* The code runs from flash through a 16 KB cache: QIO at 80 MHz (the board's original firmware ran QIO) instead of
  DIO at 40 MHz made loops 2.9 times faster, and running above the idle task 1.5 times more.
* A sleep that callbacks interrupt resumes to its original end (a 10 ms timer fired 69-90 times in `sleep_ms(500)`:
  each callback's time was added).
* On this laptop's Linux the CH340's driver (`ch341`) sometimes replays the last USB packet of a closed port when it's
  opened again (at 830 KB/s, 72 times what 115200 baud carries) and once in a while loses a packet of a reply. It
  looks like a firmware bug and isn't: the board answers in between. `mpy.py` retries entering the raw REPL.

**Wi-Fi (`FEATURES=wifi`, experimental).** The `wifi_*` functions of the other boards over the SDK's Wi-Fi and lwIP:
station (scan, connect, `STAT_*` codes, ifconfig, RSSI), access point and NTP. Checked on the board: connected
(DHCP address, gateway, DNS, -70 dBm), 16 networks scanned, the clock set from pool.ntp.org, the access point at
192.168.4.1 next to the station; a wrong password ends in `STAT_WRONG_PASSWORD`, an unknown network in
`STAT_NO_AP_FOUND`. But the radio takes about 31 KB of the DRAM while starting (28 KB connected), so this build gives
the interpreter a 32 KB stack (top-level code only, no nested calls) and builds in only `time`: importing `machine`
or `network` needs about 33 KB of stack. Scripts call `wifi_active(1)`, `wifi_connect(ssid, key)`,
`wifi_ifconfig()`, `wifi_ntp(host)` and the pin functions themselves. Making both fit needs the interpreter's own
stack use cut first.

`machine.bench()` at 160 MHz: 106 M i32 adds/s, 3.9 M f32 adds/s (no FPU), 296 MiB/s RAM writes, 5.0 M GPIO
toggles/s; Python for loops 3.8 k/s: [the boards side by side](#the-boards-side-by-side-machinebench).

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True, gpio=5)</code> on the NodeMCU V3</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      xtensa-lx106
Byte Order:        Little Endian
CPU(s):            1
Vendor ID:         Espressif
Model name:        ESP8266EX
CPU core:          Tensilica Xtensa LX106
CPU MHz:           160
CPU max MHz:       160
Clock source:      26 MHz crystal
Flags:             wifi (no FPU, no divider)
Flash size:        4 MiB
Flash mode:        QIO, 80 MHz (16 KB cache)
SRAM size:         160 KiB
PSRAM size:        0 KiB
Stack size:        52 KiB
Free DRAM:         5948
Python heap size:  20 KiB
Python heap free:  11 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             NodeMCU V3 (ESP-12, CH340)
SDK:               ESP8266_RTOS_SDK v3.4
Firmware:          0.1.0
Commit:            4e11c13
Build:             full
Uptime (ms):       37639
Reset cause:       soft reset (machine.reset)
Console bytes lost: 0
>>> machine.bench(True, gpio=5)
test at 160 MHz                             speed
native i32 add (Mop/s)                     106.29
native i32 mul (Mop/s)                      20.84
native i32 div (Mop/s)                       1.02
native i64 add (Mop/s)                       20.6
native i64 mul (Mop/s)                       2.12
native i64 div (Mop/s)                       0.21
native count leading zeros (Mop/s)          43.73
native f32 add (Mop/s)                       3.91
native f32 mul (Mop/s)                       1.86
native f32 div (Mop/s)                       0.52
native f32 sqrt (Mop/s)                      0.15
native f32 sin (Mop/s)                       0.09
native f64 add (Mop/s)                       3.26
native f64 mul (Mop/s)                       0.93
native f64 div (Mop/s)                       0.25
native f64 sqrt (Mop/s)                      0.04
native f64 sin (Mop/s)                       0.05
native RAM write (MiB/s)                    296.1
native RAM read (MiB/s)                     172.7
native RAM copy (MiB/s)                     182.0
native flash read, cached (MiB/s)            45.1
native GPIO toggle, esp-hal (M/s)            2.28
native GPIO toggle, register (M/s)           4.98
native GPIO read, register (M/s)             7.41
Python for loop (k/s)                         3.8
Python int math (x*3+i)%k (k/s)               2.2
Python float math y*a+b (k/s)                 2.5
Python function call (k/s)                    1.2
Python list append (k/s)                      1.7
Python dict set (k/s)                         1.6
Python str format (k/s)                       1.0
Python pin_write (k/s)                        1.0
Python Pin.value (k/s)                        0.3
```

Captured 2026-11-28 (lscpu on firmware 4e11c13, bench on the same code a commit before; the MAC address left out).
"Free DRAM" is what the regular build leaves for the SDK. "esp-hal" in a test's name is the shared `machine.py`'s
label: here it's the SDK's `gpio_set_level`.

</details>

#### WIZnet W5500-EVB-Pico (Raspberry Pi RP2040, Arm Cortex-M0+, W5500 Ethernet): in progress

The RP2040 with a WIZnet W5500 Ethernet chip, in [`micropython-rp2040/`](micropython-rp2040): stable Rust
(`thumbv6m-none-eabi`), rp2040-hal 0.12, no probe and no SDK. The second-stage bootloader for the board's flash is
at its start; `make flash` gets the board into the boot ROM's BOOTSEL mode (a 1200-baud touch, or `machine.bootloader()`
from MicroPython the first time) and writes the image with `picotool`.

```text
$ lsusb                                   # running micropython-rs
Bus xxx Device xxx: ID 2e8a:000a micropython-rs micropython-rs RP2040
$ journalctl -k
usb 1-2: Product: micropython-rs RP2040
cdc_acm 1-2:1.0: ttyACM0: USB ACM device
$ lsusb                                   # in BOOTSEL
Bus xxx Device xxx: ID 2e8a:0003 Raspberry Pi RP2 Boot
```

```bash
rustup target add thumbv6m-none-eabi      # and picotool (on $PATH, $PICOTOOL or ~/apps/picotool)
cd micropython-rp2040
make flash        # build, convert to UF2 (tools/uf2.py), restart the board into BOOTSEL, write it with picotool
make flash RAM_CODE=0   # the interpreter's hot loop from flash (default: from RAM)
../micropython-esp32/tools/mpy.py --port /dev/ttyACM0 run myscript.py   # the same tools as the other boards
```

The first time, the board runs MicroPython (2e8a:0005): `tools/flash.py` calls its `machine.bootloader()`; on a board
whose firmware has no USB, hold BOOTSEL while plugging it in. Keep the old firmware first: `picotool save -a
backup.bin` in BOOTSEL (`picotool load -x backup.bin` puts it back).

* The console is the chip's own USB (CDC-ACM, Raspberry Pi's VID with the Pico SDK serial port's PID 000a); as on
  the nRF52840, output waits for a terminal to open the port.
* Memory: a 35 KB heap (64 KB before HTTPS) with a table of 768 objects, 160 function slots (`machine` and all the
  network modules, with `ssl`, `json` and `select`, take about 137 slots and 435 objects), 16 statement cache entries, a 32 KB arena, 18.6 KB of TLS record buffers. The arena holds
  the text of what a session runs (`main.py`, REPL lines, raw-REPL programs) until a soft reset, since values and
  functions point into it: a 14 KB `main.py` leaves 18 KB for the REPL after Ctrl-C (with the 16 KB arena of the
  first HTTPS build, 2 KB: a `MemoryError` after a few lines); the interpreter's hot loop (39 KB of lexer, parser and evaluator) runs from RAM, copied there at boot
  (`memory.x`'s `.ram_text`, joined to the code in flash by the linker's long-branch thunks); the stack is the
  remaining 72 KB, behind a 256-byte MPU guard. A Python call takes about 15 KB of it here (a chain of the
  evaluator's frames, about 1 KB each): 6 nested calls from the top level, then `RecursionError`; `urequests.get`
  works from the top level and one function down over `http://`, from the top level over `https://` (a handshake
  needs 12 KB more).
* Flash: the first MB is the firmware's, the second the files' (32 of up to 32 KB; `tools/mpy.py put` of 27 KB in
  3.1 s), written through the boot ROM's routines from RAM (`src/flash.rs`, vendored from the rp2040-flash crate).
* Pins: GP0-15, GP20-22 (the W5500's reset and interrupt), GP25 (the green LED) and GP26-28; GP16-19 (SPI0 to the
  W5500 and its chip select) and GP23/24 (the board's supply pins) are refused. The ADC reads GP26-29 (GP29 is
  VSYS/3) and the temperature sensor (`ADC(4)`, `cpu_temp()`). PWM: 8 slices, the two pins of a slice share a
  frequency. I2C and SPI are in software on any free pins; UART0/UART1 on their pins.
* `reset_cause()`: the chip's CHIP_RESET and WATCHDOG.REASON keep their last chip-level and watchdog reset over a
  software reset (the board said "power on" after `machine.reset()`, "watchdog" after a flash), so
  `machine.reset()` and `WDT()` leave words in the watchdog's scratch registers and the boot ROM's reboot record
  counts as a hard reset; `lscpu()` shows the registers as they were at boot. A crash (a panic or a fault) marks its
  reset too: `lscpu()` says "crash" and keeps its message (`Last crash`), which the boot can't print (no terminal
  has the USB port open yet).

**Ethernet** (`network.WIZNET5K`, MicroPython's API on this board). The W5500 does TCP, UDP and ARP itself in 8 hardware
sockets, so the RP2040 keeps no IP stack: `src/w5500.rs` talks its SPI frames over SPI0 (15.6 MHz) and adds DHCP, DNS
and NTP clients (sockets 0-2); the other five are the scripts', TCP or UDP. The frozen `network`, `ntptime`,
`socket` (also as `usocket`), `ssl` (also as `ussl` and `tls`), `json` (also as `ujson`) and `urequests` (also as
`requests`; `http://` and `https://`, HTTP/1.0) are in `micropython-rp2040/modules/`. `ntptime` asks up to 3 times, 1 s
each, looking the server's name up again (a pool gives other servers), before its `OSError`.

`socket` is MicroPython's: `getaddrinfo`, TCP clients (`connect`, `send`/`sendall`/`write`, `recv`, `read`,
`readline`, `makefile`), TCP servers (`bind`, `listen`, `accept`: the W5500 socket that takes a connection becomes it,
and another free one listens on the same port for the next), UDP (`sendto`, `recvfrom`, or `connect` then `send`),
`settimeout` / `setblocking` (`None` waits forever, Ctrl-C still stops it; 0 doesn't wait), `with`, `readinto(buf,
[n])`, `recv_into(buf, [n])` and `recvfrom_into(buf, [n])` into a `bytearray` or a `memoryview`; `select`
(`poll()`, `select.select()`) from the W5500's socket states and the bytes it holds. A sixth socket at once is an `OSError`; a soft reset closes them all.

**HTTPS** (TLS 1.3, `src/tls.rs`): [`embedded-tls`](https://crates.io/crates/embedded-tls) (no_std, no allocator) on
a W5500 TCP socket; the RP2040 does the cryptography (ECDHE on P-256, AES-128-GCM, SHA-256) in about 0.7 s per
handshake: `urequests.get('https://example.com/')` takes 0.78 s against 0.11 s over `http://`. The random numbers come
from a ChaCha20 generator seeded at each handshake from the ring oscillator's random bit and the timer. `ssl` is
MicroPython's: `ssl.wrap_socket(sock, server_hostname=...)` and `ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT).wrap_socket`
give a socket with `send`/`write`, `recv`, `read`, `readline`, `close`. Limits:

* **The server's certificate is not verified** (`CERT_NONE`, MicroPython's default too): the connection is encrypted,
  but a machine in the middle could pose as the server. `CERT_REQUIRED` and `load_verify_locations` raise
  `ValueError`. The server name goes out (SNI).
* One TLS connection at a time (a second `wrap_socket` is an `OSError`); TLS 1.3 servers only (no TLS 1.2), with
  AES-128-GCM and P-256 (nearly all offer them).
* Its RAM: 18.6 KB of record buffers (a record can be 16 KB, and few servers agree to smaller ones), and 8.2 KB of
  the stack during a handshake (with less than 12 KB left: `RecursionError`).

`json` (`dumps`, `loads`, `dump`, `load`; Python, without recursion, so nesting doesn't take the call depth) is what
`urequests`' `json=` and `Response.json()` use.

**Throughput** (TCP, measured with [`micropython-rp2040/tools/lan_bench.py`](micropython-rp2040/tools/lan_bench.py)):
the PC runs a TCP server and drives the board over its USB console; the board sends (TX) or receives (RX) a block
to or from it, natively in the firmware (`lan_bench_send` / `lan_bench_recv`: the W5500 path alone) and from Python
(`socket.send` of 2 KB, `socket.recv(512)` in a loop). TX is timed by the PC, from the first byte to the last, RX by
the board; Mb/s are 10^6 bits/s of TCP payload, the median of 3 runs. The board on a 100 Mb/s link, the PC (Linux,
on the same LAN) on 1 Gb/s copper:

| Test | Bytes | Median Mb/s | Range Mb/s |
|---|---:|---:|---:|
| native TX | 4194304 | 7.45 | 7.37-7.60 |
| native RX | 4194304 | 9.15 | 9.15-9.15 |
| python TX | 1048576 | 6.36 | 5.98-6.41 |
| python RX | 1048576 | 1.39 | 1.33-1.45 |

```sh
python3 micropython-rp2040/tools/lan_bench.py [--port /dev/ttyACM0] [--repeat 5] [--markdown]
python3 micropython-rp2040/tools/lan_bench.py --serve     # only the PC's side, for a script of your own
```

What limits it is the board, not the link or the PC:

* SPI0 runs at 15.6 MHz (125 MHz / 8), so 15.6 Mb/s is the ceiling for any payload. The driver moves one byte at a
  time (it waits for the SPI FIFO before and after each), about 0.87 us per byte against the 0.51 us the clock
  allows: native RX gets 9.15 Mb/s.
* TX is lower: the driver hands the chip 2 KB (a socket's TX buffer) and waits for its SEND_OK before the next 2 KB,
  so the SPI transfer and the chip's sending don't overlap.
* From Python, a send of 2 KB costs about the same as natively (6.4 Mb/s); a `recv` returns at most 512 bytes (the
  firmware's limit for bytes returned to a script), and the call's overhead per 512 bytes makes RX 1.4 Mb/s.
* Faster would be possible: the W5500 is specified for 33.3 MHz SPI (the RP2040's SPI goes to 62.5 MHz), whole
  frames through the FIFO (or DMA), larger socket buffers, and a TX that doesn't wait for each chunk.

The tool stops a running `main.py` first (Ctrl-C, then a soft reset in the raw REPL, which doesn't start it again),
turns the watchdog off (a `main.py` may have armed it) and resets the board at the end, so `main.py` starts again.

```python
import network, urequests, ntptime
nic = network.WIZNET5K()
nic.active(True)
nic.ifconfig('dhcp')                # waits for the link (about 2 s after a reset)
print(nic.ifconfig(), nic.isconnected(), nic.config('mac'))
ntptime.settime()
r = urequests.get('http://example.com/')
print(r.status_code, r.text[:60])
r = urequests.post('https://httpbin.org/post', json={'board': 'W5500-EVB-Pico'})
print(r.status_code, r.json()['json'])

import socket, ssl                  # TLS on a socket of its own
s = socket.socket()
s.connect(socket.getaddrinfo('example.com', 443)[0][-1])
s = ssl.wrap_socket(s, server_hostname='example.com')
s.write(b'GET / HTTP/1.0\r\nHost: example.com\r\n\r\n')
print(s.readline())
s.close()

import socket                       # a TCP server: one request at a time
srv = socket.socket()
srv.bind(('0.0.0.0', 80))
srv.listen(1)
while True:
    conn, peer = srv.accept()
    conn.readline()                 # the request line (the headers aren't read here)
    conn.send(b'HTTP/1.0 200 OK\r\n\r\nhello from the W5500-EVB-Pico\r\n')
    conn.close()
```

**A Modbus TCP device** ([`scripts/modbus_device.py`](micropython-rp2040/scripts/modbus_device.py)): the board as a simulated
PLC for trying out a SCADA, a gateway or a network's bandwidth: 2000 coils and 4000 holding registers to read and
write, 2000 discrete inputs and 4000 input registers to read, with a small plant behind them (a motor that fills a
tank, counters, the chip's temperature, the LED on coil 0; the map is at the script's start).

```sh
micropython-esp32/tools/mpy.py --port /dev/ttyACM0 run micropython-rp2040/scripts/modbus_device.py   # prints its address
python3 micropython-rp2040/tools/modbus_test.py 192.168.0.122            # checks the protocol, then measures it
python3 micropython-rp2040/tools/modbus_test.py 192.168.0.122 --read-only-bench --clients 5   # reads only
```

Functions 1-6, 15, 16, 22, 23 and 43/14 (device identification), exceptions 1-3, up to 125 registers or 2000 bits at
once, requests split over TCP segments or several in one, 5 clients. The firmware answers them
(`micropython-port/src/modbus.rs`, tested on a PC; `micropython-rp2040/src/modbus.rs`, its sockets), the script only
moves the plant: the same protocol in Python managed 34 requests/s. One client from a PC on the same LAN:

| Request (function) | Requests/s | Data kB/s | Median ms | 99% ms | Max ms |
|---|---:|---:|---:|---:|---:|
| read 10 holding registers (3) | 3178 | 63.6 | 0.28 | 1.26 | 5.82 |
| read 125 holding registers (3) | 1522 | 380.5 | 0.57 | 3.13 | 5.08 |
| read 2000 coils (1) | 1492 | 372.9 | 0.62 | 3.19 | 5.12 |
| write 1 register (6) | 3761 | 7.5 | 0.24 | 0.58 | 5.68 |
| write 123 registers (16) | 1729 | 425.4 | 0.53 | 3.08 | 5.88 |
| write 121, read 125 (23) | 829 | 407.6 | 0.90 | 4.97 | 9.03 |

(The slowest answers wait for a step of the plant.) Five clients together get 5318 requests/s of 10 registers, or 2610
of 125 (652 kB/s), and one that stops reading its answers doesn't hold up the others. Checked with pymodbus 3.6.9 too.
Real PLCs are often slower: holding register 1 delays every answer
by so many ms, also while it runs. For a script of your own: `lan_modbus_start([port], [clients], [read_only],
[idle_s])`, `lan_modbus_poll(ms, [delay_ms])` in its loop, `lan_modbus_get` / `set` / `read` / `write(table, address,
...)` (tables 1-4, as the functions that read them), `lan_modbus_allow(ip)`, `lan_modbus_stats()`, `lan_modbus_stop()`.
Its tables use HTTPS's buffer, so there is no HTTPS while it runs.

**Modbus has no passwords and no encryption**, and this is a test device, not a certified one: in a production network,
give it a network segment of its own, a fixed address (`STATIC_IP`: a DHCP lease isn't renewed) and the clients'
addresses (`ALLOW`; they can be forged, so it's no replacement for a firewall). `modbus_test.py` writes: it stops at
any device that doesn't identify itself as this one.

Checked on the board: a 100 Mb/s link, an address from the router's DHCP in 4 s, DNS, NTP, `urequests.get`, `socket`
as a TCP client (example.com), a UDP client (an echo server on the PC, NTP) and a TCP server (three requests from
`curl` on the PC answered, each `accept` listening on the next free socket), HTTPS GETs from example.com, google.com,
api.github.com, wikipedia.org and httpbin.org (0.8-1.2 s each), a POST of 6 KB over HTTPS and `json=` POSTs; the
board's own `main.py` from before this firmware (WIZNET5K, DHCP, a GET every 5 s with the W5500 held in reset in
between, a watchdog) ran unchanged. The MAC is a locally administered one from the flash's unique ID.

Found while bringing it up:

* The boot ROM's float functions (the HAL's intrinsics) get the sign of an infinity wrong in their multiply:
  `-1.0 * inf` was `inf`, `float('-inf')` was `inf` (the floats conformance script caught it), in single and double
  precision alike. The ROM's doubles (`rom-v2-intrinsics`, twice as fast natively) stay off; a `FLOAT=32` build turns
  the ROM's functions off altogether (the compiler's f32 routines are nearly as fast, 0.84 against 0.96 M adds/s).
* `rp2040-flash` depends on rp2040-hal 0.11, whose ROM float functions clash with 0.12's at link time: its routines
  are vendored instead (MIT OR Apache-2.0).
* The hardware suite dropped every check with an empty detail (a parser bug, on every board); fixed, the RP2040's
  count went from 73 to 80.
* The W5500 driver's `recv` could miss a server's last data: when it arrived together with the server's FIN, between
  the check of the receive buffer and the check of the socket's state, the read returned "closed" with the data still
  in the chip (about one HTTPS request in two to wikipedia.org came back empty). The buffer is now checked once more
  after the close, and its 16-bit size register is read until two reads agree (as the datasheet says).
* google.com ends its HTTPS responses by closing the TCP connection without TLS's close_notify; that is now the end
  of the data (as in MicroPython's mbedtls), not an `OSError`.
* The first HTTPS build crashed in the handshake (the stack ran into its MPU guard: the handshake on top of
  `urequests`' calls), and the reset showed as "power on": the sticky CHIP_RESET again. Crash resets are marked now
  (above); TLS checks that 12 KB of stack is left (a stack of its own, tried next, took 16 KB from Python's for good).
* There was no `json` module (on any board), and `str.find` took no start index (now `find(sub[, start[, end]])`, as
  CPython's, in the interpreter).

`machine.bench()` at 125 MHz: 90.9 M i32 adds/s, 90.9 M GPIO toggles/s, 221 MiB/s RAM writes; Python for loops
11.9 k/s: [the boards side by side](#the-boards-side-by-side-machinebench).

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True, gpio=2)</code> on the W5500-EVB-Pico</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      armv6-m
Byte Order:        Little Endian
CPU(s):            2
Vendor ID:         Raspberry Pi
Model name:        RP2040
CPU core:          Arm Cortex-M0+ (two; one runs the interpreter)
CPU MHz:           125
CPU max MHz:       133
Clock source:      12 MHz crystal, PLL
Flags:             pio usb ethernet(w5500) (no FPU, hardware divider in SIO)
Flash size:        2 MiB
Flash:             JEDEC ef7015, QSPI, XIP with a 16 KB cache
SRAM size:         264 KiB
PSRAM size:        0 KiB
Stack size:        74 KiB
Code in RAM:       39052
Python heap size:  64 KiB
Python heap free:  55 KiB
Unique ID:         xxxxxxxxxxxxxxxx
Board:             WIZnet W5500-EVB-Pico
Temperature:       35.9 C
Firmware:          0.1.0
Commit:            9f1923c
Build:             full
Uptime (ms):       3110
Reset cause:       RUN pin, debugger or a reboot from BOOTSEL
Reset registers:   100 1 2000000 0 0 0 0 4ff824a4 20042000 1b89
Console bytes lost: 239
>>> machine.bench(True, gpio=2)
test at 125 MHz                             speed
native i32 add (Mop/s)                      90.91
native i32 mul (Mop/s)                       50.0
native i32 div (Mop/s)                       4.69
native i64 add (Mop/s)                      52.63
native i64 mul (Mop/s)                       1.96
native i64 div (Mop/s)                        0.2
native count leading zeros (Mop/s)           2.72
native f32 add (Mop/s)                       0.96
native f32 mul (Mop/s)                       1.08
native f32 div (Mop/s)                       0.73
native f32 sqrt (Mop/s)                      0.13
native f32 sin (Mop/s)                       0.02
native f64 add (Mop/s)                       0.41
native f64 mul (Mop/s)                       0.25
native f64 div (Mop/s)                        0.1
native f64 sqrt (Mop/s)                      0.04
native f64 sin (Mop/s)                       0.01
native RAM write (MiB/s)                    228.9
native RAM read (MiB/s)                      75.6
native RAM copy (MiB/s)                     140.6
native flash read, cached (MiB/s)            30.8
native GPIO toggle, esp-hal (M/s)           13.33
native GPIO toggle, register (M/s)          90.91
native GPIO read, register (M/s)            32.26
Python for loop (k/s)                        11.9
Python int math (x*3+i)%k (k/s)               8.0
Python float math y*a+b (k/s)                 8.9
Python function call (k/s)                    5.3
Python list append (k/s)                      7.2
Python dict set (k/s)                         4.7
Python str format (k/s)                       3.1
Python pin_write (k/s)                        4.1
Python Pin.value (k/s)                        1.2
```

Captured 2026-11-28 (firmware 9f1923c, with sockets and 128 function slots; the flash's unique ID left out). "Console bytes lost" counts output dropped
while no terminal had the USB port open (the boot banner). "esp-hal" in a test's name is the shared `machine.py`'s
label: here it's the board's `hw::toggle`.

</details>

#### Waveshare RP2040-Zero (and its clones): in progress

The RP2040 port (`micropython-rp2040/`) built for the RP2040-Zero: `make flash BOARD=zero` (with several RP2040 boards connected, `PORT=/dev/ttyACMn` picks
the one to restart and write: `tools/flash.py` refuses when more than one is in BOOTSEL). The same chip and firmware
as the W5500-EVB-Pico's, without the Ethernet: no `network`, `socket`, `ssl`, `urequests` modules and no `lan_*`
functions (the W5500 and TLS code is still linked, unused: 452 KB), and every GPIO is the scripts' (GP0-29; on the
Pico build GP16-19 are the W5500's). Checked on a Chinese RP2040-Zero clone (2 MB flash, JEDEC 684015): it came blank
(`~/board-backups/rp2040-zero/`).

* The RGB LED is a WS2812 on GP16 (also on the clone): `neopixel` (MicroPython's API, frozen) on the new
  `ws2812_write(pin, grb)`, which runs Raspberry Pi's ws2812 PIO program (pico-examples, 4 instructions, 800 kHz)
  on PIO0's state machine 0; `led_on()` / `led_off()` light it dim white; the constants `LED` and `RGB` are 16. The
  colours come out in the order sent (green, red, blue on the wire), checked by eye.

```python
import machine, neopixel
np = neopixel.NeoPixel(machine.Pin(RGB), 1)
np[0] = (255, 0, 0)        # red
np.write()
```

* A script nests 5 calls before `RecursionError` (a 72 KB stack); the rest as on the W5500-EVB-Pico (above): the USB
  REPL, files in the second MB, the hot loop in RAM, BOOTSEL by the 1200-baud touch.
* The hardware suite: 74 passed, 0 failed, 8 skipped (the Ethernet, the one-pin loopbacks, the other boards'
  modules), the watchdog reset included.

#### WeAct Black Pill (STM32F411CEU6, Arm Cortex-M4F): in progress

The Black Pill in [`micropython-stm32f411/`](micropython-stm32f411): an STM32F411CEU6 (Cortex-M4F, 96 MHz here, 512 KB
flash, 128 KB SRAM), a 25 MHz crystal, USB-C to the chip's OTG FS, a blue LED (PC13), the KEY button (PA0), BOOT0
and NRST buttons. Stable Rust (`thumbv7em-none-eabihf`) on [`stm32f4xx-hal`](https://crates.io/crates/stm32f4xx-hal)
0.23. Built and checked in an emulator; its first run on the board is the next step.

```sh
cd micropython-stm32f411
make backup           # the first time: read the whole 512 KB flash into ~/board-backups/blackpill-f411/
make flash            # write it through ST's ROM bootloader (DFU, dfu-util)
make emulate          # the CONSOLE=uart build in an emulator, talking to its REPL
```

* Flashing: ST's ROM bootloader in DFU mode (0483:df11) and `dfu-util`. The first time, hold BOOT0, press and
  release NRST, release BOOT0; after that `make flash` restarts this firmware into DFU itself (the 1200-baud touch,
  or `machine.bootloader()`: a mark in RAM over a reset, and the next boot jumps into the ROM at 0x1FFF0000 before
  setting anything up). `make backup` only reads (and refuses to overwrite a file).
* Clocks: the 25 MHz crystal through the PLL to 96 MHz (not the chip's 100 MHz: USB's 48 MHz comes from the same
  PLL, 96 / 2); SysTick counts milliseconds, its counter the microseconds between them.
* Console: the chip's USB as a CDC-ACM port (0483:5740, ST's Virtual COM Port ID), the RP2040 port's `usb.rs` on
  stm32f4xx-hal's OTG FS bus; or, built with `CONSOLE=uart`, USART1 on PA9 (TX) / PA10 (RX) at 115200 with a
  receive interrupt.
* Memory: a 24 KB heap, a 16 KB arena, 8 KB of module memory, 64 function slots, 8 statement cache entries (about
  69 KB of statics); the stack is the rest, about 59 KB (67 KB in the UART build), with an MPU guard under it (the
  Cortex-M4 has no stack limit register). A script nests 5 calls before `RecursionError` (the UART build, in the
  emulator). Flash: 389 KB of the chip's 512 KB. The firmware may take all of it: it
  outgrew sectors 0-6 (384 KB), so files would need a sector of 128 KB back and a smaller build.
* `machine`: pins (`Pin(n)`, n = port × 16 + pin: PA0 = 0, PB0 = 16, PC13 = 45; the constants `PA0` ... `PH1`,
  `LED`, `KEY`; open drain too; USB's and the crystals' pins refused), the LED (lit when low), time, `reset()`,
  `reset_cause()` (RCC_CSR), `bootloader()` (DFU), `unique_id()` (the 96-bit UID), `freq()`, `lscpu()`, `bench()`.
  Next: files, ADC, PWM, I2C, SPI, UART, timers, the hardware suite.

`tools/emulate.py` (Unicorn's Cortex-M4, in CI): the UART-console build boots through stm32f4xx-hal's clock bring-up
(HSERDY, PLLRDY), SysTick and USART1's interrupts through the vector table; 17 checks pass (the REPL, `freq()`,
`lscpu()` with the UID and the flash size, the reset cause, the clock, a refused console pin, a pin read back, the
LED, recursion and its depth, Ctrl-C).

#### WCH CH585 (QingKe V3C RISC-V): EXPERIMENTAL, untested on hardware

> **Experimental.** Written from WCH's datasheet (CH585DS1 V1.6) and its EVT SDK
> ([openwch/ch585](https://github.com/openwch/ch585), Apache-2.0) **without a board**: it builds, links and runs in
> an emulator; nothing has run on a chip yet. Expect the first real boot to need fixes.

The WCH CH585 in [`micropython-ch585/`](micropython-ch585): a QingKe V3C core (RV32IMBC, no FPU, up to 78 MHz), 448 KB
of CodeFlash, 128 KB of SRAM, BLE 5.4, USB full and high speed, NFC. Stable Rust (`riscv32imc-unknown-none-elf`), no
runtime crate and no SDK code: `src/startup.rs` does what WCH's `startup_CH585.S` and `highcode_init()` do.

```sh
cd micropython-ch585
make bin              # target/micropython-ch585.bin and .hex (LEVEL=medium|minimal, FLOAT=32)
make flash            # wchisp flash (USB: PB22 to GND while powering up); or WCH's WCHISPTool
python3 tools/emulate.py --check    # the firmware in an emulator, talking to its REPL
```

* Console: UART1, PA9 TX / PA8 RX, 115200 8N1 (as WCH's examples), through a 3.3 V USB-serial adapter; WCH's
  bootloader also takes firmware over that UART (PB22 low at power-up). Ctrl-C works in a running loop (UART1's
  receive interrupt sets the abort flag).
* Boot: the reset jump at 0, the vector table at 4 (one address per interrupt, WCH's word 0xF3F9BDA9 at entry 4,
  `mtvec` = 4 | 3); the clock switched to 62.4 MHz (the 16 MHz HSI through the 624 MHz PLL, / 2 / 5) by code run from
  RAM, as WCH does, since the flash's timing changes with it; WCH's CSRs (0xBC0 = 0x25, INTSYSCR 0x804 = 3, 0xBC1 =
  1); `main` in machine mode (WCH's `mret` with `mstatus` 0x88 enters it in user mode).
* Two interrupts: SysTick (62.4 MHz, a wrap interrupt every 68.8 s: 64-bit time) and UART1's receive. Exceptions
  and the NMI go to a handler that records mcause, mepc and mtval, prints them and resets (software reset, with a
  mark in `R8_GLOB_RESET_KEEP`: `lscpu()` says "crash").
* Memory: a 24 KB heap, a 16 KB arena, 8 KB of module memory, 64 function slots, 8 statement cache entries (61 KB of
  statics); the stack is the remaining 67 KB (no stack guard: the core has none, and no PMP is set up). Flash: 376 KB
  of 448 (`full`), 359 KB `medium`, 247 KB `minimal`.
* `machine`: pins (`Pin(n)`: 0-15 = PA0-PA15, 16-39 = PB0-PB23, also as `PA0` ... `PB23`; no open drain; PA8/PA9
  refused), time, `reset()`, `reset_cause()` (from `R8_RESET_STATUS`), `freq()`, `lscpu()`, `bench()`.
  `unique_id()` raises `NotImplementedError` (the chip's MAC is read through WCH's closed `libISP585.a`).
* Not yet: files (flash erase and write go through the same closed ROM library), ADC, PWM, I2C, SPI, other UARTs,
  USB, BLE, the watchdog.

`tools/emulate.py` (Unicorn's RV32IMC, CI runs it): the firmware's real image boots (the reset code, `.ramtext`
copied and called from RAM, `.data`, `.bss`), its REPL runs 14 checks (arithmetic, `machine.freq()`, `lscpu()`,
`reset_cause()`, `sleep_ms` against the clock, a pin, the console pin refused, `unique_id()`, recursion) and Ctrl-C
stops `while True: pass`. Every input byte arrives as UART1's interrupt through the vector table and the trap stub,
and SysTick starts 0.3 s before its wrap, so its interrupt runs too. Not emulated: the clock, the flash timing, the
pins, and WCH's three custom CSRs (QEMU's RISC-V core doesn't have them: those instructions become NOPs there).

The CH570D (asked for first) can't run this interpreter: it has 12 KB of SRAM, and the interpreter needs about 10 KB
for itself and 30-43 KB of stack for one top-level statement (measured on the ESP32 and the RISC-V ESP32-C3). The
CH585 is its family's chip with the RAM for it (the same QingKe V3C core).

#### Seeed XIAO STM32C5 (STM32C5A3CG, Arm Cortex-M33, two FDCAN): EXPERIMENTAL, untested on hardware

> **Experimental.** Written from ST's device pack and HAL for the STM32C5 ([stm32c5xx-dfp](https://github.com/STMicroelectronics/stm32c5xx-dfp),
> [stm32c5xx-drivers](https://github.com/STMicroelectronics/stm32c5xx-drivers), BSD-3-Clause) and Zephyr's
> `xiao_stm32c5` board files **without a board**: it builds, links and runs in an emulator, CAN included; nothing
> has run on a chip yet.

The XIAO STM32C5 in [`micropython-stm32c5/`](micropython-stm32c5): an STM32C5A3CG (Cortex-M33 with FPU, up to
144 MHz, 1 MB flash, 256 KB SRAM, two FDCAN controllers), the XIAO's pins, an LSM6DSL IMU, a TCAN3403-Q1 CAN
transceiver and Seeed's TinyUF2 bootloader. Stable Rust (`thumbv8m.main-none-eabihf`) with cortex-m-rt; there's
no PAC for the STM32C5 yet, so the registers come from ST's `stm32c5a3xx.h` and the interrupt table is in `main.rs`.

```sh
cd micropython-stm32c5
make uf2              # target/micropython-stm32c5.uf2 and .bin (LEVEL=medium|minimal, FLOAT=64)
make flash            # copy it to the XIAOC5BOOT drive (double-tap reset)
make emulate          # the firmware in an emulator: REPL and CAN checks
```

* Flash: after TinyUF2's 32 KB, at 0x08008000 (488 KB, as Zephyr's layout); cortex-m-rt sets VTOR there. The UF2
  file has no family ID: none is published for the STM32C5 (Microsoft's list, Zephyr), and the UF2 specification
  allows blocks without one; `make uf2 UF2_FAMILY=0x...` sets one if the bootloader needs it (unverified). The
  `.bin` is for SWD (STM32CubeProgrammer or probe-rs at 0x08008000).
* Clock: the reset clock, 48 MHz (HSIDIV3: the 144 MHz HSI / 3); APB undivided. The PSI to 144 MHz is a later step.
* Console: USART1 on D6 (PA9, TX) and D7 (PA10, RX), 115200 8N1, through a 3.3 V USB-serial adapter, with a receive
  interrupt (Ctrl-C stops a loop). USB CDC on the USB-C port: not yet (the USB driver is the next step).
* Memory: a 64 KB heap, a 32 KB arena, 16 KB of module memory, 128 function slots; the stack is the remaining
  120 KB, with the Cortex-M33's stack limit (MSPLIM) under it, so an overflow faults instead of overwriting the
  statics. Flash: 321 KB (`full`), 307 KB `medium`, 287 KB `minimal`.
* `machine`: pins (`Pin(n)`, n = port × 16 + pin: PA0 = 0, PB0 = 16, ...; the constants `PA0` ... `PH15`, the
  XIAO's `D0`-`D14`, `D18`, `LED`; open drain too; D6/D7 and the USB pins refused), the green LED (PB12, lit
  when low), time, `reset()`, `reset_cause()` (RCC_RSR), `unique_id()` (the 96-bit UID), `freq()`, `lscpu()`,
  `bench()`.

**CAN** (`src/can.rs`, the frozen `can` module): both FDCAN controllers by register, with MicroPython's `pyb.CAN`
API.

```python
from can import CAN
can = CAN(2, CAN.NORMAL, baudrate=500000)     # bus 2: the on-board transceiver (CAN_H, CAN_L)
can.send(b'\x01\x02\x03', 0x123)
print(can.recv(0, timeout=1000))              # (id, extframe, rtr, fmi, data)
can.send(b'hi', 0x1ABCDEF, extframe=True)

fd = CAN(1, CAN.NORMAL, baudrate=1000000, data_baudrate=4000000)   # bus 1: D11/D12, logic level
fd.send(bytes(range(64)), 0x55, fdf=True, brs=True)
CAN(2, CAN.SILENT_LOOPBACK).send(b'x', 1)     # a self test inside the controller
```

* Bus 1: FDCAN1 on D11 (PB8, RX) and D12 (PB9, TX), AF9, for an external transceiver. Bus 2: FDCAN2 on PB5/PB13,
  AF9, through the XIAO's TCAN3403-Q1; its standby pin (PB14, D18) is driven low while the bus runs, high after
  `deinit()`.
* Modes as `pyb.CAN`'s: `NORMAL`, `LOOPBACK` (out on the bus and back: TEST.LBCK), `SILENT` (listen only:
  CCCR.MON), `SILENT_LOOPBACK` (inside the controller, no bus or transceiver needed). Classic CAN (standard and
  extended IDs, remote frames) and CAN FD (up to 64 bytes, bit rate switching; a length between the FD sizes is
  padded with 0 to the next).
* Bit timing from the 48 MHz kernel clock (PCLK1, `CCIPR1.FDCANSEL` = 0 after reset): nominal rates with an 87.5 %
  sample point (80 % from 800 kbit/s), data rates with 75 % and transmitter delay compensation above 1 Mbit/s; a
  rate that 48 MHz doesn't divide exactly (say 123 457 bit/s) is a `ValueError`.
* The message RAM as ST's HAL lays it out (SRAMCAN at 0x4000AC00, 0x350 bytes per controller: 28 + 8 filters, Rx
  FIFO 0 and 1, the Tx event FIFO, a Tx queue of 3, elements of 72 bytes). No filters yet: every frame goes to Rx
  FIFO 0 (`setfilter()` raises `NotImplementedError`). `send(timeout=0)` queues (3 at a time); with a timeout it
  waits until the frame is sent, and cancels it with an `OSError` if no node ACKs it. `recv()` polls, Ctrl-C stops
  it. `state()`, `info()` (TEC, REC, pending, waiting) from PSR and ECR.

`tools/emulate.py` (Unicorn's Cortex-M33, in CI): cortex-m-rt's reset code and the firmware run from the image at
0x08008000; SysTick and USART1's interrupts are taken through the firmware's vector table (Unicorn has no NVIC: the
emulator saves the CPU's state and calls the handler, honouring PRIMASK and NVIC_ISER); a model of FDCAN1/FDCAN2
and their message RAM, from ST's definitions, loops frames back in the loopback modes and keeps them pending in
normal mode (no other node to ACK). 24 checks pass: the REPL, `lscpu()`, the UID, the clock, a refused pin, the LED,
classic CAN (standard, extended, remote frames), CAN FD with bit rate switching (20 and 21-to-24 bytes), the receive
timeout, the error state, bad IDs and lengths refused, an unACKed frame's `OSError`, an impossible bit rate, and
Ctrl-C. Not modelled: the clock tree, the pins' electrical side, CAN on a wire.

#### Seeed XIAO RP2350 (Raspberry Pi RP2350, Arm Cortex-M33): EXPERIMENTAL, untested on hardware

> **Experimental.** Built on [`rp235x-hal`](https://crates.io/crates/rp235x-hal) 0.4 and `rp235x-pac` (from
> Raspberry Pi's SVD), from the W5500-EVB-Pico's RP2040 port, **without a board**: it builds and links, and its
> UART-console build runs in an emulator; nothing has run on a chip yet.

The XIAO RP2350 in [`micropython-rp2350/`](micropython-rp2350): an RP2350A (two Cortex-M33 with FPU at 150 MHz, 520 KB
SRAM), 2 MB of flash, a yellow user LED (GP25, lit when low) and a WS2812 (GP22). Stable Rust
(`thumbv8m.main-none-eabihf`).

```sh
cd micropython-rp2350
make uf2              # target/micropython-rp2350.uf2 (LEVEL=..., FLOAT=64, CONSOLE=uart)
make flash            # BOOTSEL (the 1200-baud touch, or hold BOOT while plugging in), then picotool 2.x
make emulate          # the CONSOLE=uart build in an emulator, talking to its REPL
```

* Boot: the boot ROM's IMAGE_DEF block (rp235x-hal's `ImageDef::secure_exe()`, at 0x10000110: in the first 4 KB,
  as the ROM requires); the UF2 carries the family ID of an RP2350 Arm secure image (0xE48BFF59). `make flash`
  needs picotool 2.x (1.x doesn't know the RP2350; BOOTSEL is 2e8a:000f, not the RP2040's 0003).
* Clocks: rp235x-hal's `init_clocks_and_plls` from the 12 MHz crystal: 150 MHz, USB at 48 MHz; TIMER0 counts
  microseconds (its tick from the TICKS block, which the HAL starts).
* Console: the chip's USB as a CDC-ACM port (2e8a:000a), the RP2040 port's `usb.rs` on rp235x-hal's USB bus, with
  the 1200-baud touch into BOOTSEL; or, built with `CONSOLE=uart`, UART0 on D6 (GP0, TX) / D7 (GP1, RX) at 115200
  with a receive interrupt (for a board whose USB doesn't come up, and for the emulator).
* Pins through the PAC (SIO, IO_BANK0, PADS_BANK0): GP0-GP29, the XIAO's `D0`-`D10`, `LED`, `RGB`; open drain too.
  The RP2350's pads start isolated (PADS_BANK0 ISO): a pin is configured, then released.
* Memory: a 128 KB heap, a 32 KB arena, 32 KB of module memory, 128 function slots; the stack is the remaining
  289 KB of the 512 KB striped SRAM, with MSPLIM under it. Flash: 321 KB (`full`).
* `machine`: pins, the LED, time, `reset()` (`SOFT_RESET` next, through a watchdog scratch word as on the RP2040),
  `reset_cause()` (POWMAN's CHIP_RESET, the watchdog's REASON), `bootloader()` (the ROM's reboot into BOOTSEL),
  `freq()`, `lscpu()`, `bench()`. `unique_id()` raises `NotImplementedError` (the ID is in the OTP). Not yet: the
  second core, PIO, ADC, PWM, I2C, SPI, the WS2812, files, the Hazard3 RISC-V cores.

`tools/emulate.py` (Unicorn's Cortex-M33, in CI): the UART-console build boots from its image (the ROM skipped)
through rp235x-hal's clock bring-up (the crystal and PLLs report stable and locked; CLK_REF/SYS_SELECTED follow
CTRL's source, as the HAL waits for exactly that), RESETS, the SIO's spinlocks and GPIO, the pads, TIMER0 on the wall
clock, and UART0 with its receive interrupt through the vector table (the RP2350's atomic register aliases are
applied); 14 checks pass (the REPL, `freq()`, `lscpu()`, the reset cause, the clock, a refused console pin, a pin
read back, the LED, `unique_id()`, recursion, Ctrl-C). The USB console isn't modelled.

#### Seeed XIAO nRF54LM20A (Nordic nRF54LM20A, Arm Cortex-M33): EXPERIMENTAL, untested on hardware

> **Experimental.** On Embassy's [`nrf-pac`](https://crates.io/crates/nrf-pac) 0.4 (from Nordic's SVD,
> `nrf54lm20a-app`) and Zephyr's `xiao_nrf54lm20a` board files, **without a board**: it builds, links and runs in an
> emulator; nothing has run on a chip yet.

The XIAO nRF54LM20A in [`micropython-nrf54lm20/`](micropython-nrf54lm20): an nRF54LM20A (Cortex-M33 with FPU at 128 MHz,
a RISC-V coprocessor, 2036 KB of RRAM, 511 KB of SRAM, BLE 6, USB HS, NFC), an LSM6DS3TR-C, 8 MB of SPI flash, an
RGB LED, and a SAMD11 that is both the board's CMSIS-DAP probe and its USB serial port. Stable Rust
(`thumbv8m.main-none-eabihf`).

```sh
cd micropython-nrf54lm20
make hex              # target/micropython-nrf54lm20.hex and .bin (LEVEL=..., FLOAT=64)
make flash            # probe-rs through the SAMD11 (CHIP=... if probe-rs names it otherwise)
make emulate          # the firmware in an emulator, talking to its REPL
```

* Boot: at 0 in the RRAM, the secure state (no TF-M), so the peripherals' secure instances (0x5xxxxxxx); no
  bootloader. RAM from 0x20000100 (Zephyr keeps the first 0x60 bytes).
* Console: UARTE20 on P1.11 (TX) and P1.10 (RX), 115200 (as Zephyr's board), which the SAMD11 bridges to the USB-C
  port as a CDC-ACM serial port: no adapter needed. The nRF54's UARTE moves bytes by EasyDMA only: received
  bytes arrive in one-byte transfers into two buffers in turn (the DMA.RX.END -> DMA.RX.START shortcut; at each
  DMA.RX.READY the interrupt points the next transfer at the other buffer: Nordic's double buffering), Ctrl-C
  stops a loop; output is sent by DMA from a RAM buffer.
* Time: TIMER20 at 1 MHz (its 16 MHz clock / 2^4), 32 bits, its wraps counted at COMPARE[0] (as on the nRF52840).
* Pins: `Pin(n)` with n = port × 32 + pin (P1.08 = 40), the XIAO's `D0`-`D23`, `LED`/`BLUE` (P1.23), `RED`
  (P1.22), `GREEN` (P1.24), lit when low, and `BUTTON` (P0.09); open drain too (S0D1); the console's pins and P2
  (the SPI flash) refused.
* Memory: a 128 KB heap, a 32 KB arena, 32 KB of module memory, 128 function slots; the stack is the remaining
  294 KB, with MSPLIM under it. Flash: 311 KB of 2036 KB (`full`).
* `machine`: pins, the LEDs, time, `reset()`, `reset_cause()` (RESET.RESETREAS), `unique_id()` (FICR's 64-bit
  DEVICEID), `freq()` (OSCILLATORS.PLL.CURRENTFREQ: 128 or 64 MHz), `lscpu()`, `bench()`. Not yet: the radio, USB
  HS, ADC, PWM, I2C (the IMU), SPI (the flash), files, the RISC-V coprocessor.

`tools/emulate.py` (Unicorn's Cortex-M33, in CI): cortex-m-rt's reset code from the image at 0, TIMER20 (CAPTURE
and CC on the wall clock), and UARTE20 with EasyDMA as nrf-pac's register map has it (a transfer latches DMA.RX.PTR
and signals READY, a byte goes into that buffer and signals END, the shortcut restarts); SERIAL20's interrupt through
the vector table (the emulator calls the handler, honouring PRIMASK, NVIC_ISER and INTEN). 15 checks pass: the REPL,
`freq()`, `lscpu()`, the device ID and `unique_id()`, the reset cause, the clock, a refused console pin, a pin
read back, the LED, a 200-character line through the DMA output, recursion, Ctrl-C. TIMER20's wrap (every 71.6
minutes) isn't reached there.

#### The boards side by side (`machine.bench()`)

Measured on 2026-11-28, each board with the firmware of this checkout's code (`machine.bench(True)`, full builds; the
Arm boards with 32-bit floats, the ESP32 boards with Wi-Fi in the build and at their default 80 MHz, `CPU_MHZ`; the
TTGO, which has no LED for the pin tests, with `bench(True, gpio=25)`; the NodeMCU at its 160 MHz, the regular build
(no Wi-Fi, 64-bit floats), with `bench(True, gpio=5)`; the W5500-EVB-Pico at 125 MHz, 64-bit floats, the hot loop in
RAM, with `bench(True, gpio=2)`). In brackets: the rate per MHz (divided by the
clock), so the cores compare apart from their clocks. The full outputs are in each board's section.

| Test | XIAO MG24: EFR32MG24, Cortex-M33, 78 MHz | nice!nano: nRF52840, Cortex-M4F, 64 MHz | TTGO T-Display: ESP32, Xtensa LX6, 80 MHz | XIAO ESP32-S3: Xtensa LX7, 80 MHz | ESP32-C3 Super Mini: RISC-V, 80 MHz | NodeMCU V3: ESP8266EX, Xtensa LX106, 160 MHz | W5500-EVB-Pico: RP2040, Cortex-M0+, 125 MHz |
|---|---|---|---|---|---|---|---|
| native i32 add (Mop/s) | 56.73 (0.727) | 46.0 (0.719) | 49.23 (0.615) | 53.33 (0.667) | 53.33 (0.667) | 106.29 (0.664) | 90.91 (0.727) |
| native i32 mul (Mop/s) | 22.29 (0.286) | 24.09 (0.376) | 19.39 (0.242) | 21.33 (0.267) | 30.48 (0.381) | 20.84 (0.13) | 50 (0.4) |
| native i32 div (Mop/s) | 7.34 (0.0941) | 6.02 (0.0941) | 8.09 (0.101) | 8.19 (0.102) | 3.88 (0.0485) | 1.02 (0.00638) | 4.69 (0.0375) |
| native i64 add (Mop/s) | 32.84 (0.421) | 26.64 (0.416) | 10.32 (0.129) | 10.49 (0.131) | 17.78 (0.222) | 20.6 (0.129) | 52.63 (0.421) |
| native i64 mul (Mop/s) | 17.33 (0.222) | 13.67 (0.214) | 8.89 (0.111) | 9.14 (0.114) | 6.81 (0.0851) | 2.12 (0.0133) | 1.96 (0.0157) |
| native i64 div (Mop/s) | 0.27 (0.00346) | 0.22 (0.00344) | 0.6 (0.0075) | 0.61 (0.00762) | 0.37 (0.00462) | 0.21 (0.00131) | 0.2 (0.0016) |
| native count leading zeros (Mop/s) | 22.29 (0.286) | 18.07 (0.282) | 21.33 (0.267) | 22.86 (0.286) | 2.79 (0.0349) | 43.73 (0.273) | 2.72 (0.0218) |
| native f32 add (Mop/s) | 39.0 (0.5) | 24.25 (0.379) | 18.28 (0.229) | 19.39 (0.242) | 0.85 (0.0106) | 3.91 (0.0244) | 0.96 (0.00768) |
| native f32 mul (Mop/s) | 36.71 (0.471) | 29.77 (0.465) | 18.28 (0.229) | 19.39 (0.242) | 0.62 (0.00775) | 1.86 (0.0116) | 1.08 (0.00864) |
| native f32 div (Mop/s) | 5.2 (0.0667) | 4.22 (0.0659) | 0.46 (0.00575) | 1.55 (0.0194) | 0.41 (0.00512) | 0.52 (0.00325) | 0.73 (0.00584) |
| native f32 sqrt (Mop/s) | 0.71 (0.0091) | 0.64 (0.01) | 0.53 (0.00663) | 0.59 (0.00737) | 0.26 (0.00325) | 0.15 (<0.001) | 0.13 (0.00104) |
| native f32 sin (Mop/s) | 0.04 (<0.001) | 0.03 (<0.001) | 0.07 (<0.001) | 0.07 (<0.001) | 0.03 (<0.001) | 0.09 (<0.001) | 0.02 (<0.001) |
| native f64 add (Mop/s) | 0.52 (0.00667) | 0.36 (0.00562) | 1.62 (0.0203) | 1.57 (0.0196) | 0.66 (0.00825) | 3.26 (0.0204) | 0.41 (0.00328) |
| native f64 mul (Mop/s) | 0.6 (0.00769) | 0.45 (0.00703) | 0.81 (0.0101) | 0.83 (0.0104) | 0.35 (0.00437) | 0.93 (0.00581) | 0.25 (0.002) |
| native f64 div (Mop/s) | 0.43 (0.00551) | 0.33 (0.00516) | 0.16 (0.002) | 0.18 (0.00225) | 0.21 (0.00262) | 0.25 (0.00156) | 0.1 (<0.001) |
| native f64 sqrt (Mop/s) | 0.16 (0.00205) | 0.12 (0.00187) | 0.16 (0.002) | 0.16 (0.002) | 0.13 (0.00163) | 0.04 (<0.001) | 0.04 (<0.001) |
| native f64 sin (Mop/s) | 0.02 (<0.001) | 0.01 (<0.001) | 0.03 (<0.001) | 0.03 (<0.001) | 0.02 (<0.001) | 0.05 (<0.001) | 0.01 (<0.001) |
| native RAM write (MiB/s) | 129.9 (1.67) | 86.2 (1.35) | 235.3 (2.94) | 234.8 (2.94) | 149.9 (1.87) | 296.1 (1.85) | 228.9 (1.83) |
| native RAM read (MiB/s) | 117.7 (1.51) | 76.4 (1.19) | 63.9 (0.799) | 83.6 (1.04) | 121.1 (1.51) | 172.7 (1.08) | 75.6 (0.605) |
| native RAM copy (MiB/s) | 75.9 (0.973) | 58.0 (0.906) | 118.7 (1.48) | 118.4 (1.48) | 108.4 (1.35) | 182 (1.14) | 140.6 (1.12) |
| native flash read, cached (MiB/s) | 60.9 (0.781) | 62.1 (0.97) | 51.8 (0.647) | 83.1 (1.04) | 9.9 (0.124) | 45.1 (0.282) | 30.8 (0.246) |
| native GPIO toggle, esp-hal (M/s) | 7.61 (0.0976) | 8.03 (0.125) | 3.62 (0.0452) | 3.18 (0.0398) | 5.38 (0.0673) | 2.28 (0.0142) | 13.33 (0.107) |
| native GPIO toggle, register (M/s) | 7.61 (0.0976) | 14.46 (0.226) | 9.7 (0.121) | 10.16 (0.127) | 11.64 (0.146) | 4.98 (0.0311) | 90.91 (0.727) |
| native GPIO read, register (M/s) | 6.37 (0.0817) | 12.05 (0.188) | 7.44 (0.093) | 5.12 (0.064) | 12.31 (0.154) | 7.41 (0.0463) | 32.26 (0.258) |
| Python for loop (k/s) | 11.3 (0.145) | 7.6 (0.119) | 11.5 (0.144) | 13.3 (0.166) | 13.1 (0.164) | 3.8 (0.0238) | 11.9 (0.0952) |
| Python int math (x*3+i)%k (k/s) | 7.6 (0.0974) | 5.2 (0.0813) | 8.1 (0.101) | 9.2 (0.115) | 9.1 (0.114) | 2.2 (0.0138) | 8 (0.064) |
| Python float math y*a+b (k/s) | 8.4 (0.108) | 5.8 (0.0906) | 8.7 (0.109) | 9.9 (0.124) | 9.5 (0.119) | 2.5 (0.0156) | 8.9 (0.0712) |
| Python function call (k/s) | 4.8 (0.0615) | 3.3 (0.0516) | 4.9 (0.0613) | 5.6 (0.07) | 5.7 (0.0713) | 1.2 (0.0075) | 5.3 (0.0424) |
| Python list append (k/s) | 7.0 (0.0897) | 5.0 (0.0781) | 6.5 (0.0813) | 8.1 (0.101) | 8.1 (0.101) | 1.7 (0.0106) | 7.2 (0.0576) |
| Python dict set (k/s) | 4.4 (0.0564) | 3.0 (0.0469) | 4.1 (0.0512) | 4.6 (0.0575) | 4.1 (0.0512) | 1.6 (0.01) | 4.7 (0.0376) |
| Python str format (k/s) | 4.1 (0.0526) | 2.8 (0.0437) | 2.4 (0.03) | 5.2 (0.065) | 2.3 (0.0287) | 1 (0.00625) | 3.1 (0.0248) |
| Python pin_write (k/s) | 3.7 (0.0474) | 2.6 (0.0406) | 2.9 (0.0362) | 3.6 (0.045) | 3.5 (0.0437) | 1 (0.00625) | 4.1 (0.0328) |
| Python Pin.value (k/s) | 1.1 (0.0141) | 0.8 (0.0125) | 0.9 (0.0112) | 1.1 (0.0138) | 0.9 (0.0112) | 0.3 (0.00187) | 1.2 (0.0096) |

What the numbers say:

* Integer adds take about a cycle each on every core (0.62-0.73 per MHz). The C3 has no count-leading-zeros
  instruction (2.79 against 18-23 M/s on the others) and no FPU: its f32 add is 0.85 M/s against 18-39 M/s on the others. The
  ESP32's FPU has no divide either (f32 div 0.46 M/s, against 1.55 on the S3 and 4-5 on the Arm cores).
* Per MHz the S3 and C3 run Python fastest (for loops 0.166 and 0.164 per MHz), then the MG24 and the TTGO's ESP32
  (0.145, 0.144) and the nRF52840 (0.119); in absolute terms the four at 78-80 MHz are close (11.3-13.3 k/s), the
  nRF52840 at 64 MHz behind (7.6 k/s).
* Pins: the nRF52840 toggles a pin by register fastest (14.5 M/s at 64 MHz), then the C3 (11.6), the S3 (10.2), the
  ESP32 (9.7) and the MG24 (7.6).
* RAM writes: the ESP32 and the S3 are fastest (235 MiB/s at 80 MHz); flash reads through the cache are slowest on
  the C3 (9.9 MiB/s).
* f32 `sqrt` and `sin` run in software everywhere (`libm`; the FPUs' square root instruction isn't used), and doubles
  are software on all seven (single-precision or no FPU).
* The ESP8266 adds integers as fast per MHz as the others (0.664), at twice their clock, but has no FPU (f32 add 3.9
  M/s) and no divider (i32 div 1.0 M/s); its RAM is the fastest of all (296 MiB/s writes). Python runs 3-4 times
  slower than on the 80 MHz ESP32 boards (for loops 3.8 k/s, 0.024 per MHz): the interpreter runs from flash
  through a 16 KB cache (the ESP32 keeps its hot loop in IRAM, which the ESP8266 hasn't room for), so most of a
  loop pass is cache misses.
* The RP2040 toggles a pin fastest of all, one per cycle (90.9 M/s at 125 MHz: SIO's GPIO_OUT_XOR), and has a
  hardware divider (i32 div 4.7 M/s). No FPU: floats are the compiler's routines (the boot ROM's are faster but get
  the sign of an infinity wrong, see its section). Python runs about as fast as on the 80 MHz ESP32 boards with its
  hot loop in RAM (for loops 11.9 k/s, function calls 5.3 k/s).

#### ESP32-S3, ESP32-C3 and ESP32-C6 (`CHIP=esp32s3`, `CHIP=esp32c3`, `CHIP=esp32c6`)

The chip is a Cargo feature (`esp32`, the default, `esp32s3`, `esp32c3` or `esp32c6`) and a build target
(`xtensa-esp32s3-none-elf`; the C3 and C6 are RISC-V: `riscv32imc-unknown-none-elf` and
`riscv32imac-unknown-none-elf`, linked by rust-lld); the Makefile picks both from `CHIP`. What differs ([`src/chip.rs`](micropython-esp32/src/chip.rs)):

| | ESP32 | ESP32-S3 (pins as on the XIAO ESP32-S3) | ESP32-C3 (pins as on the ESP32-C3 Super Mini) | ESP32-C6 (pins as on the XIAO ESP32-C6; EXPERIMENTAL) |
|-|-------|-----------------------------------------|-----------------------------------------------|----------------------------------------------------|
| CPU | Xtensa, 2 cores, FPU | Xtensa, 2 cores, FPU | RISC-V, 1 core, no FPU (floats in software), 80 or 160 MHz | RISC-V with atomics, 1 core (the LP core isn't used), no FPU, 80 or 160 MHz |
| Console | UART0 through the board's USB-to-serial chip | The chip's own USB port (USB-Serial/JTAG); no other chip needed | The same | The same |
| GPIO | 0-39; 34-39 input-only | 0-21, 26-48, all can be outputs; 19/20 are USB, 26-37 flash and PSRAM | 0-21; 11-17 flash, 18/19 USB | 0-30; 12/13 USB, 24-30 the module's flash |
| ADC (`adc_read`, `adc_mv`, `machine.ADC`) | GPIO34, 36, 39 | GPIO1, 2, 3 (the XIAO's A0-A2), calibrated by esp-hal from the chip's eFuse values | GPIO0, 1, 3, calibrated the same way; full scale about 2.5 V | GPIO0, 1, 2 (the XIAO's A0-A2), calibrated the same way; full scale taken as 3.3 V (to measure) |
| I2C (default pins) | SDA 21, SCL 22 | SDA 5, SCL 6 (the XIAO's D4/D5) | SDA 6, SCL 7 (8 is the LED, 9 the BOOT button) | SDA 22, SCL 23 (the XIAO's D4/D5) |
| Script pins | see `GENERIC_PINS` | 0, 4, 7-18, 21, 38-48 (the XIAO's D3 = 4, D6/D7 = 43/44, D8-D10 = 7-9) | 2, 4, 5, 8 (LED), 9 (BOOT, the `buttons` LEFT), 10, 20, 21 | 3-11, 14-21 (the XIAO's D3 = 21, D6/D7 = 16/17, D8-D10 = 19/20/18; 15 the LED, 9 BOOT, 3/14 the RF switch) |
| SPI (`spi_init`) | SPI3 | SPI3 | SPI2 (its only one for scripts) | SPI2 (the same) |
| Main stack | 170 KB, 91 KB with Wi-Fi | 170 KB, 116 KB with Wi-Fi (the driver's heap goes in `dram2`) | 156 KB, 93 KB with Wi-Fi | 279 KB, 191 KB with Wi-Fi |
| App image | 442 KB, 902 KB with Wi-Fi | 440 KB, 854 KB with Wi-Fi | 462 KB, 896 KB with Wi-Fi | 462 KB, 968 KB with Wi-Fi |

(`make report`, `LEVEL=full` and 64-bit floats, at commit 16cafdb. The stack shrank as the firmware grew: the C3's
was 115 KB with Wi-Fi in its first build, and 85 KB when it passed the hardware suite.)

The C3's core has no atomic instructions: the firmware's read-modify-write atomics go through `portable-atomic`, which
esp-hal sets up for a single core (the C6's core has them, so there they are the native ones). `make report` reads
RISC-V stack frames too.

**The ESP32-C6 is EXPERIMENTAL**: built from esp-hal 1.0's C6 support and checked without a board. It builds at every
level, with Wi-Fi, `FLOAT=32` and `CPU_MHZ=160` (in CI as `c6-full` and `c6-wifi`), and espflash turns it into a
flashable image. Its single SRAM holds the code that runs from RAM and the data, so the stack is the biggest of the
ESP32 builds. Not checked yet, so the first flash may need fixes: the console on USB, the ADC's full scale (3.3 V
from Espressif's figures), the reset causes, Wi-Fi (the driver's heap is the 64 KB `dram2` and 8 KB of the main RAM,
as on the C3), and the pin choices for boards other than the XIAO. The XIAO ESP32-C6's RF switch is left as the board
starts (`GPIO3` low powers it, `GPIO14` picks the ceramic antenna, low, or the U.FL connector, high); if Wi-Fi hears
little, drive them from a script: `Pin(3, Pin.OUT).value(0)`.

Measured on an ESP32-C3 Super Mini (`CHIP=esp32c3 FEATURES=wifi`, 80 MHz): flashed and ran at the first try, with no
buttons (it comes up as `303a:1001`); the REPL, `tools/mpy.py`, the LED, pins, pull-ups, `Pin.irq()` (5 edges, 5
callbacks), `machine.Timer`, I2C, ADC; Wi-Fi with its small on-board antenna: 14 networks in 0.74 s, connected in 4.7
s, NTP in 59 ms, the access point next to the station. Speed: a 20 000-pass loop in 3.3 s, the same as the S3 (1.5 s with
`CPU_MHZ=160`, the C3's top speed); 2000 float operations in 0.44 s (software floats). Stack with Wi-Fi: 42.8 KB for a top-level statement, 6.6 KB per call
(RISC-V frames are smaller), the worst case found 109 KB of the 115 KB. (Those are the first C3 firmware's figures;
since then a call takes less stack, and the 85 KB stack of a later build passed the hardware suite with Wi-Fi.)

The first flash of a board that runs other firmware (Arduino, CircuitPython) needs its bootloader: hold BOOT (the
XIAO's B button), press and release RESET (R), keep BOOT down a second more, then release it. The chip then shows up
as `303a:1001` (`lsusb`) and `make flash CHIP=esp32s3` works. If it then prints `waiting for download`, press R once:
the reset after that first flash can land in the bootloader again. From then on espflash resets it over USB by
itself. The XIAO has no antenna on the board: snap the one from its box onto the U.FL connector, or Wi-Fi hears
almost nothing (scans find no networks, its own access point is weak).

Measured on a Seeed XIAO ESP32-S3 (`CHIP=esp32s3 FEATURES=wifi`, 80 MHz): the REPL, `tools/mpy.py` (exec, run,
files), Ctrl-C, the LED, pins with pull-ups and pull-downs, `machine.Timer` (a 50 ms timer fires 20 times a second),
the I2C bus, the ADC pins; Wi-Fi: a scan found 6 networks in 0.9 s, connected with DHCP in 4.5 s, NTP in 58 ms, the
access point next to the station. Stack: a top-level statement takes 43.5 KB, recursion stops at `MAX_CALL_DEPTH` (8
calls, 113 KB) before the stack guard, and the worst case found takes 130 KB of the 141 KB.

Wi-Fi and the ADC: the radio's calibration uses the same SAR ADC as `adc_read`/`adc_mv`/`machine.ADC` and changes
its settings (the controller, attenuations, and on the S3 the calibration code, which esp-hal only writes when it
changes). So with Wi-Fi running, each ADC call sets ADC1 up again first, as ESP-IDF does before every one-shot reading:
0.12 ms more per call on the S3 at 80 MHz (0.41 instead of 0.28 ms for one sample, 1.26 instead of 1.14 ms for 64).
Builds without Wi-Fi are unchanged.

The S3's USB-Serial/JTAG port ignores a flush while its previous packet is still going out, so a short write right
after another one would wait for the next write (the raw REPL's closing `\x04>`, and `mpy.py` timed out). The
firmware flushes once more while it waits for input ([`serial_input.rs`](micropython-esp32/src/serial_input.rs)).

**PSRAM** (`make flash CHIP=esp32s3 FEATURES=wifi,psram`): the interpreter's heap and its object table go into the
external RAM (esp-hal maps it at boot; `PSRAM_MODE` is `octal` for the S3, as on the XIAO's 8 MB module, `quad`
otherwise, e.g. an ESP32 WROVER with `FEATURES=psram`). Without PSRAM on the board, the internal 32 KB heap is used.
`machine.lscpu()` shows the `PSRAM size`. On the XIAO ESP32-S3 (80 MHz): a **7.25 MB heap** with 65 535 object
entries (instead of 32 KB and 512); 10 000 rows of `[i, 'row %d' % i, {'v': i * 2}]` (40 000 objects) in 2.1 s, a 1 MB
string and a 2 MB `bytes` object; scripts run as fast as with the internal heap (string formatting twice as fast: the
heap rarely fills). A collection costs about 17 µs per live object (PSRAM is slower than internal RAM): 6 ms with 500,
81 ms with 5000, 0.34 s with 20 000, 1 s with 40 000 live objects; `CPU_MHZ=240` shortens it.

Both chips' USB port is their own USB-Serial/JTAG controller, the same on the S3 and the C3:

```text
$ lsusb
Bus 001 Device 042: ID 303a:1001 Espressif USB JTAG/serial debug unit
Bus 001 Device 041: ID 303a:1001 Espressif USB JTAG/serial debug unit
$ journalctl -k                           # (its serial number is the chip's MAC address)
usb 1-1: New USB device found, idVendor=303a, idProduct=1001, bcdDevice= 1.01
usb 1-1: Product: USB JTAG/serial debug unit
usb 1-1: Manufacturer: Espressif
cdc_acm 1-1:1.0: ttyACM0: USB ACM device
$ lsusb -v -d 303a:1001                   # (excerpt)
  bcdUSB 2.00, bDeviceClass 239 Miscellaneous Device, MaxPower 500mA, 3 interfaces:
  CDC (EP 2 IN); CDC Data (EP 1 OUT, EP 1 IN): the console, /dev/ttyACM*;
  vendor-specific (EP 2 OUT, EP 3 IN): the JTAG debugger
```

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True)</code> on the XIAO ESP32-S3</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      xtensa
Byte Order:        Little Endian
CPU(s):            2
Vendor ID:         Espressif
Model name:        ESP32-S3
CPU core:          Xtensa LX7
Revision:          v0.2
CPU MHz:           80
CPU max MHz:       240
Flags:             fpu wifi ble usb-jtag
Flash size:        8 MiB
SRAM size:         512 KiB
PSRAM size:        8 MiB
Stack size:        104 KiB
Python heap size:  7424 KiB
Python heap free:  7415 KiB
Wi-Fi heap size:   72 KiB
Wi-Fi heap free:   72 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             Seeed XIAO ESP32-S3 (or another ESP32-S3)
Firmware:          0.1.0
Commit:            664c4ca
Build:             full wifi psram
Uptime (ms):       11119
Reset cause:       soft reset
>>> machine.bench(True)
test at 80 MHz                              speed
native i32 add (Mop/s)                      53.33
native i32 mul (Mop/s)                      21.33
native i32 div (Mop/s)                       8.19
native i64 add (Mop/s)                      10.49
native i64 mul (Mop/s)                       9.14
native i64 div (Mop/s)                       0.61
native count leading zeros (Mop/s)          22.86
native f32 add (Mop/s)                      19.39
native f32 mul (Mop/s)                      19.39
native f32 div (Mop/s)                       1.55
native f32 sqrt (Mop/s)                      0.59
native f32 sin (Mop/s)                       0.07
native f64 add (Mop/s)                       1.57
native f64 mul (Mop/s)                       0.83
native f64 div (Mop/s)                       0.18
native f64 sqrt (Mop/s)                      0.16
native f64 sin (Mop/s)                       0.03
native RAM write (MiB/s)                    234.8
native RAM read (MiB/s)                      83.6
native RAM copy (MiB/s)                     118.4
native flash read, cached (MiB/s)            83.1
native GPIO toggle, esp-hal (M/s)            3.18
native GPIO toggle, register (M/s)          10.16
native GPIO read, register (M/s)             5.12
Python for loop (k/s)                        13.3
Python int math (x*3+i)%k (k/s)               9.2
Python float math y*a+b (k/s)                 9.9
Python function call (k/s)                    5.6
Python list append (k/s)                      8.1
Python dict set (k/s)                         4.6
Python str format (k/s)                       5.2
Python pin_write (k/s)                        3.6
Python Pin.value (k/s)                        1.1
```

Captured 2026-11-28 (`make flash CHIP=esp32s3 FEATURES=wifi,psram`, firmware 664c4ca; the MAC address left out). The same figures as with the firmware
from 14 commits before. "esp-hal" in a test's name: the pin toggled through esp-hal's GPIO driver.

</details>

<details>
<summary>Example output: <code>machine.lscpu(True)</code> and <code>machine.bench(True)</code> on the ESP32-C3 Super Mini</summary>

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      riscv32
Byte Order:        Little Endian
CPU(s):            1
Vendor ID:         Espressif
Model name:        ESP32-C3
CPU core:          RISC-V RV32IMC
Revision:          v0.4
CPU MHz:           80
CPU max MHz:       160
Flags:             wifi ble usb-jtag
Flash size:        4 MiB
SRAM size:         400 KiB
PSRAM size:        0 KiB
Stack size:        84 KiB
Python heap size:  32 KiB
Python heap free:  23 KiB
Wi-Fi heap size:   72 KiB
Wi-Fi heap free:   72 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             ESP32-C3 Super Mini (or another ESP32-C3)
Firmware:          0.1.0
Commit:            664c4ca
Build:             full wifi
Uptime (ms):       54272
Reset cause:       soft reset
>>> machine.bench(True)
test at 80 MHz                              speed
native i32 add (Mop/s)                      53.33
native i32 mul (Mop/s)                      30.48
native i32 div (Mop/s)                       3.88
native i64 add (Mop/s)                      17.78
native i64 mul (Mop/s)                       6.81
native i64 div (Mop/s)                       0.37
native count leading zeros (Mop/s)           2.79
native f32 add (Mop/s)                       0.85
native f32 mul (Mop/s)                       0.62
native f32 div (Mop/s)                       0.41
native f32 sqrt (Mop/s)                      0.26
native f32 sin (Mop/s)                       0.03
native f64 add (Mop/s)                       0.66
native f64 mul (Mop/s)                       0.35
native f64 div (Mop/s)                       0.21
native f64 sqrt (Mop/s)                      0.13
native f64 sin (Mop/s)                       0.02
native RAM write (MiB/s)                    149.9
native RAM read (MiB/s)                     121.1
native RAM copy (MiB/s)                     108.4
native flash read, cached (MiB/s)             9.9
native GPIO toggle, esp-hal (M/s)            5.38
native GPIO toggle, register (M/s)          11.64
native GPIO read, register (M/s)            12.31
Python for loop (k/s)                        13.1
Python int math (x*3+i)%k (k/s)               9.1
Python float math y*a+b (k/s)                 9.5
Python function call (k/s)                    5.7
Python list append (k/s)                      8.1
Python dict set (k/s)                         4.1
Python str format (k/s)                       2.3
Python pin_write (k/s)                        3.5
Python Pin.value (k/s)                        0.9
```

Captured 2026-11-28 (`make flash CHIP=esp32c3 FEATURES=wifi`, firmware 664c4ca; the MAC address left out). The same figures as with the firmware
from 14 commits before. "esp-hal" in a test's name: the pin toggled through esp-hal's GPIO driver.

</details>

Not there yet on the S3: its second core, and the TTGO's display build.

> [!IMPORTANT]
> On a TTGO T-Display, build with `FEATURES=tft`. The default build doesn't start the display or its backlight, so the screen stays dark.

### Quick start (Docker + Make)

Run these in the `micropython-esp32/` folder. The build runs inside the official `espressif/idf-rust:esp32_latest`
Docker image, so you don't need the Xtensa toolchain on your machine. Flashing and the monitor run on the host with `espflash`.

```bash
cd micropython-esp32

make flash THONNY=1                          # generic ESP32 with the REPL (Thonny, mpremote, tools/mpy.py)
make flash THONNY=1 FEATURES=tft             # TTGO T-Display with the REPL, runs scripts/ttgo_demo.py
make flash FEATURES=tft                      # ... locked: no REPL, it only runs its program (below)
make flash SCRIPT=scripts/blink.py           # run your own script
make flash FEATURES=tft SCRIPT=scripts/help.py
make flash PORT=/dev/ttyUSB0                 # pick a serial port explicitly
make flash FEATURES=tft CPU_MHZ=240          # 3x faster scripts (more current)
make flash LEVEL=minimal                     # smallest interpreter: no classes, formatting or files

make build                                   # build only
make report                                  # memory of the last build: regions, stack, biggest frames
make monitor                                 # serial monitor only (CTRL+R reset, CTRL+C exit)
make erase-files                             # delete all files on the board (keeps the firmware)
make clean                                   # remove build artifacts
```

| Make variable | Default | Meaning |
|---------------|---------|---------|
| `THONNY` | *(empty: locked)* | `THONNY=1`: the REPL on the USB port, the `>>>` prompt and the raw REPL that Thonny, mpremote and `tools/mpy.py` use. Without it the firmware is [locked](#locked-firmware-no-repl-the-default): it only runs its program |
| `FEATURES` | *(empty)* | Cargo features passed as `--features ...`: `tft` (the TTGO's display), `wifi` (the [`network` module](#the-network-module-wi-fi)), e.g. `FEATURES=tft,wifi` |
| `LEVEL` | `full` | The interpreter's [feature level](#feature-levels): `full` (everything: Thonny, `machine`), `medium` (classes, formatting) or `minimal` (smallest) |
| `FLOAT` | `64` | Float precision: `64` (double, like CPython) or `32` (single, like MicroPython's ESP32 port; computed by the FPU, see [Single precision](#single-precision-float32)) |
| `CPU_MHZ` | `80` | CPU clock: `80` (least current, for batteries), `160` or `240` (scripts run 2× / 3× faster). Fixed in the firmware, `machine.freq()` reports it |
| `SCRIPT` | *(empty: the board's demo)* | Python file to embed, relative to `micropython-esp32/`. It must be inside the repository, because the Docker build only sees the repository |
| `ERASE_FILES` | *(empty)* | Files on the board survive `make flash`. `ERASE_FILES=1` deletes them all (then the embedded `SCRIPT` runs at boot, as no `main.py` is left); `make erase-files` does the same without flashing |
| `PORT` | *(empty, espflash picks the saved port)* | Serial port for `flash` / `monitor` |

The `SCRIPT` file is compiled into the firmware (`include_str!`). To change scripts without reflashing, use the REPL
or upload them over USB (next section).
Docker builds keep the Cargo registry in `target/cargo-registry`, so crates are downloaded only once.

Without Docker/Make (the `esp` toolchain installed locally with `espup`):

```bash
cargo build --release                                       # generic ESP32
MPY_SCRIPT=scripts/blink.py cargo build --release           # with your own script
cargo build --release --features tft                        # TTGO T-Display
espflash flash --monitor target/xtensa-esp32-none-elf/release/micropython-esp32
```

### Locked firmware (no REPL): the default

A firmware built without `THONNY=1` keeps its programs to itself. At boot it runs `main.py` from flash (or the built-in
`SCRIPT`), the USB port shows the program's output, and nothing typed reaches the interpreter: no `>>>` prompt, no
raw REPL (Thonny, mpremote and `tools/mpy.py` can't connect), Ctrl-C doesn't stop the program (its own `input()` still
reads the port). When the program ends, its timers and pin interrupts go on and the port says `program ended; no REPL
in this firmware`; RESET runs it again. So nobody can read its files over USB.

Getting a program onto a locked board:

```bash
make flash THONNY=1 FEATURES=tft             # 1. with the REPL: develop, then save the program
tools/mpy.py save scripts/vibe_radar.py      #    (main.py, and its data files with tools/mpy.py put)
make flash FEATURES=tft                      # 2. locked: the files stay, main.py runs at every boot

make flash FEATURES=tft SCRIPT=scripts/vibe_radar.py ERASE_FILES=1   # or: the program built into the firmware
```

To change it later, flash `THONNY=1` again (the files are kept). What the lock doesn't do: the flash chip itself can
still be read with `espflash read-flash` (the program is plain text there). Only the ESP32's flash encryption stops
that, and it burns eFuses for good. Other boards (RP2040, MG24, nRF52840, ESP8266, ...) keep their REPL.

### REPL and uploading scripts over USB

With `THONNY=1`, at boot the board runs `main.py` from flash if one is saved, otherwise the built-in script, and then
starts a **REPL** on the USB serial port (115200 baud), like MicroPython. On the TTGO, the prompt and output also appear on the screen.

```text
$ make monitor                      # or: mpremote connect /dev/ttyACM0 repl, picocom, screen, ...
>>> x = 21
>>> x * 2
42
>>> def blink(n):
...     while n: pin_toggle(LED); sleep_ms(200); n -= 1
...
>>> blink(6)
>>> while True: pass
Traceback (most recent call last):  # after pressing Ctrl-C
  File "<stdin>", line 1, in <module>
KeyboardInterrupt
>>>
```

| Key | What it does |
|-----|--------------|
| Enter | Runs the line. A line ending in `:` starts a block; an empty line runs the block |
| Backspace, Up arrow | Edit the line; recall the previous line |
| Ctrl-C | Stops the running script, even inside `while True:` or `sleep_ms()`, or clears the line |
| Ctrl-D | Soft reset (on an empty line): clears variables and functions, runs `main.py` again |
| Ctrl-E | Paste mode: paste code with its indentation, Ctrl-D runs it, Ctrl-C cancels |
| Ctrl-A / Ctrl-B | Enter / leave the raw REPL (for tools) |

Every line that runs stays in memory until the next soft reset, because variables and functions point into their
source text. The REPL has 32 KB for that; when it runs out, press Ctrl-D.

**Tools.** The firmware speaks MicroPython's raw REPL protocol, so `mpremote` can run code on it, and
[`tools/mpy.py`](micropython-esp32/tools/mpy.py) adds saving `main.py` to flash:

```bash
tools/mpy.py watch scripts/blink.py      # rerun the file on the board every time you save it
tools/mpy.py watch scripts/blink.py --save   # ... and keep each version as main.py
tools/mpy.py run scripts/blink.py        # run a file and print its output (no reflashing)
tools/mpy.py exec "print(6 * 7)"
tools/mpy.py save scripts/blink.py       # store as main.py in flash: it runs at every boot
                                         # (a .py over 32704 bytes goes without its comments, their
                                         # lines left empty: tracebacks keep the source's line numbers)
tools/mpy.py cat                         # print the saved main.py
tools/mpy.py erase                       # remove it (the built-in script runs again)
tools/mpy.py reset                       # soft reset, as Ctrl-D: runs main.py again
tools/mpy.py ls                          # files on the board (see "Files on the board")
tools/mpy.py put lib.py                  # copy a file to the board
tools/mpy.py get data.txt                # copy a file from the board
tools/mpy.py rm old.py                   # delete a file on the board

mpremote connect /dev/ttyACM0 run scripts/blink.py
mpremote connect /dev/ttyACM0 exec "print(ticks_ms())"
mpremote connect /dev/ttyACM0 repl
```

**Is the board's firmware up to date?** The firmware records the git commit it's built from (`make` takes it
from git; `-dirty` when tracked files had uncommitted changes). The banner shows it
(`micropython-rs 0.1.0 (e3f938c) REPL on ESP32`), as do `machine.lscpu()['Commit']` and the raw REPL's `#@version`.
Before every command `tools/mpy.py` compares it with the checkout. When the firmware is older (or so old that it
doesn't report a version), it warns and prints the `make flash` command for the board's chip, level and features:

```
mpy.py: warning: the board's firmware is from commit 1988909, 1 commit(s) older than this
checkout (e3f938c), with changes to the firmware since (e.g. micropython-esp32/src/wifi.rs).
  Flash the current firmware, from micropython-esp32/:
    make flash FEATURES=tft,wifi
```

Commits that only change docs, tests, examples, `tools/` or `scripts/` don't count. The command runs anyway, and
`--no-check` skips the comparison.

**Edit-and-run workflow (`watch`).** Open the file in any editor (VS Code, Thonny as an editor, nano, ...) and run
`tools/mpy.py watch myapp.py` in a terminal. Every time the file is saved:

1. CPython checks the syntax first (the board runs a subset of Python, so anything CPython rejects would fail there
   too); a syntax error is shown with its line number and the previous version keeps running.
2. The running program is stopped (Ctrl-C, works for endless loops too), the board is soft-reset, and the new
   version starts. Its output appears live; runtime errors show the board's line number.
3. With `--save`, each version is also stored as `main.py`; when you stop watching (Ctrl-C), the board soft-resets
   and keeps running it on its own.

```text
$ tools/mpy.py watch myapp.py
watching myapp.py - save it to rerun it on the board, Ctrl-C to stop

--- 21:33:46 running myapp.py ---
version 1, tick 0
version 1, tick 1
--- stopped ---

--- 21:33:49 running myapp.py ---
version 2, tick 100
myapp.py:2: syntax error: unexpected EOF while parsing - not uploaded
--- 21:33:55 running myapp.py ---
--- ZeroDivisionError: division by zero (line 2) ---
```

**Thonny 3.2.7** (the version in Ubuntu 20.04's apt) works in its own MicroPython mode: *Tools → Options →
Interpreter → MicroPython (generic)*, then pick the board's port. The file browser shows the board's files
(*View → Files*), files open from and save to the board (*File → Save as → MicroPython device*), *Run* (F5) runs the
editor's code on the board, *Stop* interrupts it, the shell and the variables view work. See
[Thonny support](#thonny-support) for how this is tested. **Thonny 4.x and 5.x** (from thonny.org, and pip) work the
same way: *Tools → Options → Interpreter → MicroPython (generic)*.

`tools/mpy.py` needs `pyserial` and takes `--port` (default `/dev/ttyACM0`, or `$MPY_PORT`). It exits with status 1
when the script raises an error. `mpremote`'s file commands work too (`mpremote fs ls`, `fs cp main.py :main.py`,
`fs cat`, `fs rm`; there are no directories, so `fs mkdir` fails). Like with MicroPython, `mpremote` soft-resets the
board before each command unless you add `resume`.

If `main.py` hangs the board, press Ctrl-C at boot, or run `tools/mpy.py erase`.

### Files on the board

The firmware has a small flat file system (no directories) in the `vfs` flash partition, defined in
[`micropython-esp32/partitions.csv`](micropython-esp32/partitions.csv): a 3 MB app partition plus 960 KB for files,
so the same layout fits ESP32 boards with 4 MB or more flash. `main.py` lives there and runs at boot.

```bash
tools/mpy.py ls                          # list files
tools/mpy.py put scripts/calculator.py   # copy a file to the board (as calculator.py)
tools/mpy.py put notes.txt data.txt      # ... under another name
tools/mpy.py get data.txt                # copy it back to the PC
tools/mpy.py rm data.txt                 # delete it
tools/mpy.py save scripts/voltmeter.py   # = put as main.py
```

```text
$ tools/mpy.py ls
main.py 1512
calculator.py 4780
# 2 of 30 files, max 32704 bytes each
```

| Property | Value |
|----------|-------|
| Files | Up to 30, flat (no directories), names of 1–40 characters from `A-Z a-z 0-9 . _ -` |
| File size | Up to 32 704 bytes each (one 32 KB slot per file) |
| Crash safety | A new version is written to a free slot and committed last; the old one is dropped only after that. A reset or power cut while saving keeps the previous version (tested by resetting the board in the middle of an upload) |
| Wear | Each save goes to the next free slot, so rewriting `main.py` spreads over the whole partition |
| Integrity | Every file has a checksum; a damaged file reads as `OSError: file corrupted` |
| Transfer | Hex-encoded in 2 KB chunks (binary-safe): about 4 KB/s up and 5 KB/s down at 115 200 baud |
| Errors | `OSError: no such file`, `file too large`, `bad file name`, `no free file slot` |

* Saving needs one free slot, even to replace a file, because the new version is written before the old one is
  dropped. With 30 files, delete one first.
* Files survive `make flash`; `make flash ERASE_FILES=1` or `make erase-files` deletes them all.
* A `main.py` saved by older firmware (in the `nvs` partition) is moved into the file system at the first boot.
* If the firmware is flashed without `partitions.csv` (no `vfs` partition), it says so at boot and runs without files.
* Scripts use the same files with `open()` and the `os` module (below).

**Files in Python scripts:**

```python
import os
with open('log.txt', 'a') as f:                 # 'r', 'w', 'a', plus 'b' for bytes
    f.write('%d mV\n' % adc_mv(36))
with open('log.txt') as f:
    for line in f:                              # also f.read([n]), f.readline(), f.readlines()
        print(line.strip())
print(os.listdir(), os.stat('log.txt')[6], os.size('log.txt'))
os.rename('log.txt', 'old.txt')
os.remove('old.txt')
```

| Function | What it does |
|----------|--------------|
| `open(name, mode='r')` | A file object: `read([n])`, `readline()`, `readlines()`, `write(s)` (returns the count), `close()`, `flush()`, `tell()`, `seek(pos)`, `for line in f`, `with`; attributes `name`, `closed`, `mode` |
| `os.listdir([path])` | All file names (`path` can only be `''`, `'/'` or `'.'`: there are no directories) |
| `os.remove(name)`, `os.rename(old, new)` | Delete / rename a file |
| `os.stat(name)` | `(mode, 0, 0, 0, 0, 0, size, 0, 0, 0)`, like MicroPython |
| `os.size(name)` | The size in bytes (micro:bit style; Thonny uses it) |
| `os.statvfs('/')` | `(bsize, frsize, blocks, bfree, bavail, ...)` with one block per 32 KB file slot |
| `os.uname()`, `os.sync()` | System name tuple; `sync` does nothing (files are saved when closed) |
| `os.getcwd()`, `os.chdir(path)` | `''` (no directories), and `chdir` accepts only `''` / `'/'` |
| `os.mkdir()`, `os.rmdir()` | `OSError` (`EPERM`): there are no directories |

* Text mode (`'r'`, `'w'`) reads and writes `str` (UTF-8); binary mode (`'rb'`, `'wb'`) `bytes`. Reads go
  straight from flash into a new string, so a whole 32 KB file can be read only if the heap has room for it; read
  big files in parts (`f.read(512)`) or line by line.
* Writing streams to flash; the new version replaces the old one when the file is closed (crash safe, see above).
  **One file can be open for writing at a time**: opening a second one saves and closes the first. A file that is
  never closed isn't saved, so use `with`.
* Errors are `OSError` with the usual numbers and names: `[Errno 2] ENOENT: no such file` (`e.errno == 2`), 22 for a bad name, 27
  for a file over 32 KB, 28 when all 30 slots are taken.
* On a PC, `mpy-cli` gives scripts a folder, with subfolders (`--ram`: this flat file system in RAM, gone when the
  script ends); see "On a PC, without a board" above.
* Embedding: `Interpreter::with_files(&RefCell<dyn FileSystem>)`; `flatfs::FlatFs` implements `FileSystem` for any
  `Flash`, and `flatfs::RamFlash` keeps one in RAM. A file system with folders says so (`FileSystem::has_dirs`) and
  implements `resolve`, `list_dir`, `stat`, `mkdir`, `rmdir`, `chdir` and `getcwd`; the flat defaults keep the
  boards as they are (with the `host` level, paths may be 255 bytes instead of 40).

The file system itself is hardware-independent code in the core library
([`src/flatfs.rs`](src/flatfs.rs)): any board provides a `Flash` implementation (read, write into erased flash,
erase 4 KB sectors). Its tests run on the PC against a simulated NOR flash, including a power cut at every
possible write during a replace.

#### Thonny support

Thonny reads and saves device files by running Python helper code on the board through the raw REPL. Thonny 3.2.7
(Ubuntu 20.04) uses strings with escapes, `bytes` and `binascii` (files travel hex-encoded), dict comprehensions,
`print(..., sep=, end=)`, `repr()`, `globals()`, `try`/`except`, `del` and `open()`. A board's flat file system
matches Thonny's "device without directories" mode: `os.getcwd()` returns `''`, which is how Thonny (3.2.7 as well as
4.x and 5.x) detects it (`mpy-cli`'s folder answers `/`: Thonny's directory mode, which also needs set literals), and then it lists files with `os.listdir()` and `os.size()`. Thonny 4.x/5.x first load a helper
class onto the board (imports and `try`/`except` in the class body, `@builtins.classmethod` methods calling
`cls.builtins.print(...)`), and use `sys.path`.

**How it's tested.** `tools/thonny_e2e.py` runs Thonny's *own* backend code (no GUI) against the interpreter:
`mpy-cli --repl` speaks the same REPL protocol as the firmware, and a pseudo-terminal connects it to Thonny's serial
connection. It checks connecting, the file browser, saving and opening a text file and a binary file with every byte
value, the shell (statements, expressions, tracebacks), *Run*, *Stop* on an endless loop, *Stop/Restart* (soft
reboot), the variables view, the storage info and deleting. `tools/thonny5_e2e.py` does the same with the backend of
Thonny 4.x/5.x (tested with 4.1.7 and 5.0.0), and `tools/mpremote_e2e.py` with mpremote. They all run in CI:

```bash
pip install pyserial jedi asttokens mpremote
pip download --no-deps thonny==3.2.7 -d /tmp/thonny
python3 -m zipfile -e /tmp/thonny/thonny-3.2.7-py3-none-any.whl /tmp/thonny/src
pip download --no-deps thonny==5.0.0 -d /tmp/thonny5
python3 -m zipfile -e /tmp/thonny5/thonny-5.0.0-py3-none-any.whl /tmp/thonny5/src
cargo build --manifest-path micropython-pc/Cargo.toml
python3 tools/thonny_e2e.py /tmp/thonny/src             # add --port /dev/ttyACM0 to test a real board
python3 tools/thonny5_e2e.py /tmp/thonny5/src
python3 tools/mpremote_e2e.py
```

`python3 tools/pty_repl.py` prints a port (`/dev/pts/N`) with the interpreter on it, to try Thonny, mpremote or a
terminal against it on a PC without a board.

### Example scripts

| Script | Shows |
|--------|-------|
| [`scripts/demo.py`](micropython-esp32/scripts/demo.py) | Default for the generic build: language features, time, ADC, I²C scan, LED blink and PWM dimming |
| [`scripts/ttgo_demo.py`](micropython-esp32/scripts/ttgo_demo.py) | Default for the TTGO: the above plus buttons, battery ADC and a status bar drawn on the screen |
| [`scripts/help.py`](micropython-esp32/scripts/help.py) | `help()`: every function and constant of the build |
| [`scripts/blink.py`](micropython-esp32/scripts/blink.py) | `pin_mode`, `pin_toggle`, `sleep_ms` |
| [`scripts/button.py`](micropython-esp32/scripts/button.py) | Counting button presses with a pull-up and debouncing, timed with `ticks_ms` |
| [`scripts/pwm_fade.py`](micropython-esp32/scripts/pwm_fade.py) | Fading an LED, and a 50 Hz servo pulse |
| [`scripts/i2c_scan.py`](micropython-esp32/scripts/i2c_scan.py) | Scanning the I²C bus, and reading registers with `i2c_write_read` |
| [`scripts/yard_lights.py`](micropython-esp32/scripts/yard_lights.py) | Yard lights: an LED strip on at sunset and off at sunrise, for months. Sunrise/sunset computed from the location, the clock from NTP, EU summer time, a watchdog, a status screen. See [Yard lights app](#yard-lights-app) (`FEATURES=tft,wifi`) |
| [`scripts/wifi_scanner.py`](micropython-esp32/scripts/wifi_scanner.py) | A Wi-Fi scanner app in the calculator's style: networks strongest first with signal bars, dBm, channel and security; a details page with signal quality and BSSID; two-button navigation (`FEATURES=tft,wifi`); on a PC: `mpy-cli micropython-esp32/scripts/wifi_scanner.py`, in a window with the laptop's Wi-Fi card |
| [`scripts/wifi_ap.py`](micropython-esp32/scripts/wifi_ap.py) | `network.WLAN(network.AP_IF)`: the board's own Wi-Fi network, showing devices as they join and leave (`FEATURES=wifi`) |
| [`scripts/vibe_radar.py`](micropython-esp32/scripts/vibe_radar.py) | VIBE RADAR: how far away is the other board? ESP-NOW distance from the signal both ways, a radar, an RSSI scope, link stats, hot & cold, boops; TTGO with `L`/`R` buttons, headless (LED, serial) on other boards (`FEATURES=tft,espnow`). For batteries: 30 s without a friend heard or a button pressed, deep sleep (screen off, counted down for 5 s); RESET starts it again |
| [`scripts/espnow_chat.py`](micropython-esp32/scripts/espnow_chat.py) | `espnow`: boards broadcasting to each other and sending direct messages, with no access point; the same script on each (`FEATURES=espnow`) |
| [`scripts/ble_scanner.py`](micropython-esp32/scripts/ble_scanner.py) | A Bluetooth LE scanner app: the devices around, strongest first, with name, signal, maker and address (`FEATURES=tft,ble`) |
| [`scripts/ble_thermometers.py`](micropython-esp32/scripts/ble_thermometers.py) | BLE thermometers: temperature, humidity and battery of the sensors around (ATC, pvvx, BTHome, Xiaomi, Govee advertisements), 3 to a page, and those a nice!nano relays (`FEATURES=tft,ble`) |
| [`scripts/ble_beacon.py`](micropython-esp32/scripts/ble_beacon.py) | `gap_advertise`: the TTGO as a BTHome v2 sensor (battery voltage, button presses) that phones, Home Assistant and the thermometers app read (`FEATURES=tft,ble`) |
| [`scripts/web_server.py`](micropython-esp32/scripts/web_server.py) | A web server: a page with the uptime, battery and Wi-Fi signal, buttons for the backlight, `/api` as JSON; on your network or the board's own access point (`http://192.168.4.1/`) (`FEATURES=tft,wifi`) |
| [`scripts/mqtt_sensor.py`](micropython-esp32/scripts/mqtt_sensor.py) | An MQTT sensor: battery, signal and uptime every 30 s, a last will, backlight commands, Home Assistant discovery (`umqtt.simple`, `FEATURES=tft,wifi`) |
| [`scripts/wifi_connect.py`](micropython-esp32/scripts/wifi_connect.py) | `network.WLAN`: scan, connect with error handling, `ifconfig()` (`FEATURES=wifi`) |
| [`scripts/machine_demo.py`](micropython-esp32/scripts/machine_demo.py) | `from machine import Pin, ADC, PWM, I2C, UART, SPI, WDT`: the `machine` module, checked with two jumper wires |
| [`scripts/stack_budget.py`](micropython-esp32/scripts/stack_budget.py) | How much native stack calls, blocks and recursion take (`stack_peak()`) |
| [`scripts/bus_loopback.py`](micropython-esp32/scripts/bus_loopback.py) | UART and SPI checked with one jumper wire each (TX to RX, MOSI to MISO) |
| [`scripts/adc.py`](micropython-esp32/scripts/adc.py) | Averaging ADC samples and converting them to millivolts |
| [`scripts/tft_clock.py`](micropython-esp32/scripts/tft_clock.py) | An uptime clock drawn with `text()` (TTGO only) |
| [`scripts/display_demo.py`](micropython-esp32/scripts/display_demo.py) | `import display`: lines, rectangles, circles, triangles, pixels and text, with timings (TTGO only) |
| [`scripts/calculator.py`](micropython-esp32/scripts/calculator.py) | A two-button calculator app: a keypad on the screen, `buttons` events, `global` state (TTGO only) |
| [`scripts/voltmeter.py`](micropython-esp32/scripts/voltmeter.py) | A voltmeter: calibrated mV readout, min/max/average, sweeping graph, battery gauge (TTGO only; on a PC: `mpy-cli micropython-esp32/scripts/voltmeter.py`, its inputs set in the window) |

### Calculator app (TTGO T-Display)

[`scripts/calculator.py`](micropython-esp32/scripts/calculator.py) is a complete app in about 190 lines of Python on top
of the `display` and `buttons` modules:

```text
┌──────────────────────────────┐
│ 12 +                     345 │   pending operation (small), current number (big)
├───────┬───────┬───────┬──────┤
│   7   │   8   │   9   │  /   │
│   4   │   5   │   6   │  *   │   the highlighted key is orange
│   1   │   2   │   3   │  -   │
│   C   │   0   │   =   │  +   │
└───────┴───────┴───────┴──────┘
```

| Button | Short press | Hold (600 ms) |
|--------|-------------|---------------|
| LEFT (GPIO0) | Move to the next key | Move to the previous key |
| RIGHT (GPIO35) | Press the highlighted key | Delete the last digit |

It works like a pocket calculator: integers up to 9 digits per entry, operations run left to right (`2 + 3 * 4 =` → 20),
division rounds toward zero, and division by zero or results beyond ±999 999 999 999 show `Error` (C clears it).

```bash
tools/mpy.py run scripts/calculator.py     # try it (Ctrl-C in the terminal to stop the script on the board)
tools/mpy.py save scripts/calculator.py    # make it the app that starts at every boot
tools/mpy.py erase                         # back to the built-in demo
```

### Voltmeter app (TTGO T-Display)

[`scripts/voltmeter.py`](micropython-esp32/scripts/voltmeter.py) turns the board into a small measuring instrument:

```text
┌──────────────────────────────────────┐
│ AIN GPIO36 HOLD [####] 87%  01:23:45 │  input, HOLD flag, battery level, uptime
│ 1234 mV                    3.95 V    │  input in mV (big), battery voltage
│ min 1201  max 1340  avg 1288         │  statistics since the last reset
│3300┬─────────────────────────────────│
│    │      ╱╲      ╱╲                 │  sweeping graph, 20 points per second,
│1650┤ ────╱──╲────╱──╲──── │          │  grey cursor = where the next point goes
│    │          ╲╱      ╲╱             │
│   0┴─────────────────────────────────│
└──────────────────────────────────────┘
```

| Button | Short press | Hold (600 ms) |
|--------|-------------|---------------|
| LEFT (GPIO0) | Switch input: GPIO36 ↔ GPIO39 | Reset min / max / average |
| RIGHT (GPIO35) | HOLD: freeze the readings | Graph range: 3300 → 1650 → 825 mV full scale |

* Each point is the average of 16 readings (`adc_mv(pin, 16)`); the average shown is a moving average.
* The uptime (top right, `HH:MM:SS`, hours go past 99) counts from power-on, not from when the script started, so
  starting from a full battery it shows how long the battery has lasted. It restarts on power-on, a reset button press
  or a watchdog reset; a soft reset (Ctrl-D, `tools/mpy.py`) keeps it running.
* Below about 150 mV the ESP32 ADC reads 0, shown as `< 150 mV`; at the top of its range it saturates, shown as `> 3.1 V`.
* The battery level is linear from 3.3 V (0 %) to 4.2 V (100 %) for a Li-ion cell. Above 4.25 V it shows `CHG`
  (on USB, a charging cell reads about 4.4–4.5 V). Below 3.0 V no usable cell is connected, so the gauge shows a grey
  icon, `USB` and `no battery` instead of a misleading 0 %.
* To match a multimeter, measure one known voltage and set `CAL_NUM` / `CAL_DEN` (gain) and `CAL_OFFSET` (mV) at the
  top of the script.

> [!WARNING]
> ADC pins take 0–3.3 V only. Measure higher voltages through a resistor divider, and never connect more than 3.3 V
> (or a negative voltage) directly to GPIO36/39.

```bash
tools/mpy.py run scripts/voltmeter.py      # try it
tools/mpy.py save scripts/voltmeter.py     # start it at every boot
```

#### ADC accuracy

`adc_mv()` uses ESP-IDF's linear "Vref" characterization for ADC1 at 11 dB attenuation
(`mV = (vref * 196602 / 4096 * raw + 32768) / 65536 + 142`), with the reference voltage the factory stored in eFuse.
ESP-IDF adds a lookup table for the top of the 11 dB range, which isn't included here, so readings above about
2.6 V are a few percent less accurate. Useful range: about 0.15–3.1 V. Averaging (`samples`) reduces the noise.

The firmware also works around an `esp-hal` 1.0 bug: on the ESP32, `Adc::new` sets the result inversion bit only for
ADC2, so ADC1 readings (GPIO32–39) came out mirrored (`4095 - value`; an unconnected pin read 4095 instead of 0).
`Board::new` sets `SENS.sar_read_ctrl.sar1_data_inv` like ESP-IDF does.
| [`scripts/watchdog.py`](micropython-esp32/scripts/watchdog.py) | The watchdog resetting a hung script, and `reset_cause()` after the reboot |
| [`scripts/errors.py`](micropython-esp32/scripts/errors.py) | A forbidden pin reported as `ValueError` with its line number |

### Yard lights app

[`scripts/yard_lights.py`](micropython-esp32/scripts/yard_lights.py) switches an LED strip on at sunset and off at
sunrise, every day, unattended for months: the board computes sunrise and sunset for its location, gets the time from
NTP over Wi-Fi and follows the EU summer time rules. It uses `machine.Pin`, `machine.WDT`, `network.WLAN`, `ntptime`,
`time` and `math`, and, on the TTGO, `display` and `buttons` (without them it runs headless and reports to the serial
port).

```sh
# edit the configuration at the top of the script (Wi-Fi, location, pin), then:
make flash FEATURES=tft,wifi
python3 tools/mpy.py save scripts/yard_lights.py     # runs at every power-up
```

| Setting | Default | Meaning |
|---------|---------|---------|
| `WIFI_SSID`, `WIFI_PASSWORD` | | The network (a 2.4 GHz IoT network is fine: it's only used for NTP) |
| `LATITUDE`, `LONGITUDE` | 52.4064, 16.9252 (Poznań) | Degrees, north and east positive |
| `UTC_OFFSET`, `EU_SUMMER_TIME` | 1, `True` | Poland: CET (UTC+1), CEST (UTC+2) from the last Sunday of March to the last Sunday of October, 01:00 UTC |
| `LED_PIN`, `LED_ACTIVE_HIGH` | 26, `True` | The pin to the MOSFET or relay; `False` for relay modules that switch on with a low input |
| `SUN_ANGLE` | -0.833 | The sun's height at the switch: -0.833 is sunrise/sunset, -6 civil dusk/dawn (about 35 min later/earlier) |
| `ON_DELAY_MIN`, `OFF_ADVANCE_MIN` | 0, 0 | Minutes after sunset / before sunrise |
| `NIGHT_BREAK` | `None` | `((0, 30), (5, 0))`: off from 00:30 to 05:00 local time, to save power |
| `LIGHTS_WITHOUT_CLOCK` | `False` | The lights while the clock isn't set yet (no Wi-Fi after a power cut) |
| `NTP_HOST`, `SYNC_HOURS` | `pl.pool.ntp.org`, 6 | Where and how often to set the clock |
| `SCREEN_SECONDS`, `WATCHDOG_MS` | 60, 60000 | The screen goes dark after this long; the board resets if the script stops for this long |

The screen shows the state (ON in orange, OFF), why (after sunset, daylight, night break, manual), the next switch,
today's sunrise and sunset, the clock's state and the Wi-Fi signal. Buttons: LEFT wakes the screen, holding it
switches the lights by hand until the next scheduled switch; RIGHT shows the details page (location, time zone, last
sync, IP address, time running), holding it sets the clock from NTP now.

**Wiring.** A 12 V LED strip needs a switch between the strip and its supply: a logic-level N-channel MOSFET (gate to
GPIO26 through 100 Ω, 100 kΩ from gate to ground, drain to the strip's minus, source to ground), or a 3.3 V relay
module. Connect the grounds of the supply and the board. Power the board from the strip's supply through a 5 V
step-down converter. Don't drive the strip from the GPIO itself: a pin gives 20-40 mA.

**Running for months.** The clock is set again every 6 hours (the ESP32's clock drifts a few seconds a day). When
Wi-Fi or NTP fails, it retries after 1, 2, 4 ... up to 30 minutes, and Wi-Fi reconnects when the router comes back.
The watchdog resets the board if the script hangs or stops on an error; after a reset the clock is gone until
the first NTP answer (seconds when Wi-Fi works). Sunrise and sunset use NOAA's solar equations (Meeus): within 24 s of
[astral](https://pypi.org/project/astral/) for Poznań over 2026-2028 (36 s for civil dusk), and the time zone matched
CPython's `Europe/Warsaw` at every hour of those 3 years. Polar day and night are handled (off all day, on all day).

Measured on the TTGO (`FEATURES=tft,wifi`, 80 MHz): the first sync with connecting to Wi-Fi 1.1-4.7 s; a schedule check
(every second) 9 ms; a redraw 80-110 ms; sunrise/sunset for a day 80 ms, done twice a day. Stack at most 81 KB of the
102 KB, heap 19 KB and 137 objects free. Switching checked by setting the clock to a minute before and after sunset,
sunrise and the night break; after Ctrl-C at the `>>>` prompt, the watchdog reset the board after 62 s and `main.py`
started again.

Nice to have: a DS3231 RTC module on I²C (keeps the time without Wi-Fi after a power cut), a light sensor (an LDR on
GPIO36) to switch on early on dark days, PWM dimming (`machine.PWM` on the MOSFET's gate, e.g. 30 % after midnight),
and a motion sensor (PIR, `Pin.irq()`) for full brightness when someone walks by.

### Two boards together: a BLE thermometer relay (nice!nano + TTGO)

A thermometer's Bluetooth signal often doesn't reach the room with the screen. Here a nice!nano (nRF52840) halfway
repeats the readings over the air, and a TTGO T-Display (ESP32) shows them. No wires between the boards, no Wi-Fi, no
pairing: each board only needs power.

```text
 thermometer             nice!nano                          TTGO T-Display
 (ATC, pvvx, ...)        scripts/ble_relay.py               scripts/ble_thermometers.py

 A4:C1:38:E9:76:99 ~~~~> scans all the time,          ~~~~> scans 5 s at a time,
 its own advertisement   repeats the reading as a           files it under the MAC inside:
        .                pvvx frame sent from               ATC_E97699  20.5 C  47%  "relay"
        .                E4:C1:38:E9:76:99                          ^
        . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . .
          in range of the TTGO too: the sensor's own reading is shown instead
```

| Board | Firmware | Script (as `main.py`) | Job |
|-------|----------|-----------------------|-----|
| nice!nano v2 / SuperMini (nRF52840) | [`micropython-nrf52/`](micropython-nrf52) | [`ble_relay.py`](micropython-nrf52/scripts/ble_relay.py) | reads the thermometers around and advertises their readings again |
| LilyGO TTGO T-Display (ESP32) | [`micropython-esp32/`](micropython-esp32), `FEATURES=tft,ble` | [`ble_thermometers.py`](micropython-esp32/scripts/ble_thermometers.py) | shows every thermometer, heard directly or through the relay |

**The thermometer** has to send readable advertisements: ATC1441 or pvvx firmware (Xiaomi LYWSD03MMC and others), BTHome
v2, older Xiaomi (MiBeacon, unencrypted) or Govee. A stock LYWSD03MMC encrypts its readings, so it can't be relayed until
it's [flashed with the ATC/pvvx firmware](https://pvvx.github.io/ATC_MiThermometer/TelinkMiFlasher.html).

**Setting it up.** With both boards plugged in, the ports can swap: `ls -l /dev/serial/by-id/` tells them apart (the
nice!nano's name has `micropython-rs_nRF52840` in it).

```bash
# 1. the nice!nano: firmware, then the relay as its boot program
cd micropython-nrf52
make flash
../micropython-esp32/tools/mpy.py --port /dev/ttyACM1 save scripts/ble_relay.py
../micropython-esp32/tools/mpy.py --port /dev/ttyACM1 reset

# 2. the TTGO: firmware with the screen, Bluetooth and the REPL (Ctrl-C leaves the monitor), then the thermometers app
cd ../micropython-esp32
make flash FEATURES=tft,ble THONNY=1 CPU_MHZ=240 PORT=/dev/ttyACM0
tools/mpy.py --port /dev/ttyACM0 save scripts/ble_thermometers.py
tools/mpy.py --port /dev/ttyACM0 reset
```

Both now start by themselves: put the nice!nano on a USB charger between the thermometers and the TTGO. On the TTGO, `L`
turns the page (hold: back), `R` switches Celsius / Fahrenheit, and hold `R` shows or hides the sensors without readable
values.

**Checking it.** On a PC the nice!nano prints a JSON line for each new reading (and at least every 5 minutes):

```text
main.py from flash (12150 bytes); built-in scripts/boot.py not used
ble_relay: scanning; relaying on; lines on USB and on the UART (TX D1, RX D0, 115200 baud)
{"mac": "a4:c1:38:e9:76:99", "name": "ATC_E97699", "type": "ATC", "temp": 20.70, "hum": 47.0, "batt": 83, "mv": 2950, "rssi": -56}
```

On the TTGO each row ends with where its reading came from: `ATC -65 dBm` is the sensor itself, `relay -54 dBm` came
through the nice!nano (the dBm are then the relay's signal, not the sensor's).

**How it works**

* The relay advertises one sensor at a time, the next one every 300 ms (`ROTATE_MS`), while its scan goes on. The frame
  is pvvx's custom format: service data 0x181A with the sensor's MAC, temperature, humidity, battery mV and %, and a
  counter, plus the name (its first 10 characters). Other receivers that read pvvx's format can decode it too.
* Each sensor gets an address of its own, its MAC with the top two bits set (`a4:...` becomes `e4:...`, a random static
  address). With one address for all of them the TTGO would see only one: the ESP32's controller reports a device once
  per scan.
* The TTGO sees that the address and the MAC in the frame differ, and files the reading under the MAC: one row per
  thermometer. The sensor's own advertisements win; the relayed ones take over when it wasn't heard for two scans (10 s).

**Limits**

* A thermometer that stops (an empty battery) is repeated with its last reading until the relay forgets it, after 10
  minutes (`FORGET_S`); the TTGO drops a sensor 2 minutes after the last frame it heard.
* Use one relay per place: a second one in range would take the first one's frames for sensors and repeat them.
* Up to 24 devices in the relay's table and 20 in the TTGO's, other Bluetooth devices around included for a moment.
* The readings are sent in the clear, as the thermometers themselves do.
* No Wi-Fi or MQTT on the way: a plain ESP32's firmware here has either Bluetooth or Wi-Fi. To get the readings into a
  PC, read the relay's JSON lines from its USB port.

**Measured on the two boards** (2026-12-11, one ATC thermometer): the relayed frame carried the sensor's own values
(20.50 °C, 46 %, 82 %, 2948 mV). With the sensor's own advertisements ignored, as if it were out of range, its row was
`['ATC_E97699', 'relay', 20.5, 47.0, 82, 2948, -54]`; with them, `['ATC_E97699', 'ATC', 20.6, 47, 83, 2951, -65]`, still
one row. The range wasn't measured. The merging is also tested on the PC (`thermometer_relay_frames` in
`tests/bluetooth_module.rs`, the app's own code).

### Hardware API

The names follow MicroPython's `time` and `machine` modules, as flat functions. The [`machine` module](#the-machine-module)
wraps them in MicroPython's classes (`Pin`, `ADC`, `PWM`, `I2C`, `UART`, `SPI`, `WDT`).
Pins are plain GPIO numbers.

| Area | Functions | Notes |
|------|-----------|-------|
| Time | `sleep_ms(ms)`, `sleep_us(us)`, `ticks_ms()`, `ticks_us()`, `ticks_diff(new, old)` | `delay_ms(ms)` is an alias of `sleep_ms`. Ticks count from boot as 64-bit values and don't wrap |
| GPIO | `pin_mode(pin, mode)`, `pin_write(pin, value)`, `pin_read(pin)`, `pin_toggle(pin)` | Modes: `OUT`, `IN`, `IN_PULLUP`, `IN_PULLDOWN`, `OUT_OD` (open drain), `OUT_OD_PULLUP`. `pin_write` on an unconfigured pin makes it an output; `pin_read` on one makes it an input. Outputs read back their own level |
| ADC | `adc_read(pin)`, `adc_mv(pin, [samples])`, `adc_vref()` | `adc_read`: raw 12-bit value (0–4095, 11 dB attenuation) on GPIO34, 36 and 39. `adc_mv`: millivolts, averaged over `samples` readings (default 16), calibrated with the chip's eFuse reference voltage (`adc_vref()`, e.g. 1135 mV). See [ADC accuracy](#adc-accuracy) |
| PWM | `pwm(pin, freq, duty)`, `pwm_u16(pin, freq, duty)`, `pwm_stop(pin)` | `duty` in percent (0–100), or for `pwm_u16` as 0–65535 (MicroPython's `duty_u16`). Up to 4 pins at once, each with its own frequency (LEDC timers 0–3). The duty resolution adapts to the frequency (14 bits at 50 Hz for servos). `pwm_stop` leaves the pin as a low output |
| I²C | `i2c_init(sda, scl, [freq])`, `i2c_scan()`, `i2c_write(addr, data)`, `i2c_read(addr, n)`, `i2c_write_read(addr, data, n)`, `i2c_probe(addr)`, `i2c_read_reg(addr, reg)`, `i2c_read_reg16(addr, reg)`, `i2c_write_reg(addr, reg, value)` | 100 kHz on SDA = GPIO21, SCL = GPIO22 at boot; `i2c_init` moves the bus to other allowed pins or changes the speed (1 kHz – 1 MHz). `i2c_scan()` returns the addresses as `bytes` (`for a in i2c_scan(): print(hex(a))`). `data` is `bytes` (or a `str`); reads return `bytes`, up to 512 at a time. `i2c_write_read` writes (e.g. a register number) and reads back without a stop in between. 16-bit reads are big-endian. A device that doesn't answer raises `OSError` |
| UART | `uart_init(tx, rx, [baud])`, `uart_write(data)`, `uart_read([n], [timeout_ms])`, `uart_any()` | UART1 on any two allowed pins, default 115 200 baud (300 to 5 000 000). `uart_write` returns the bytes sent; `uart_read` waits until `n` bytes (default 512) or `timeout_ms` (default 100) and returns what came, possibly `b''`; `uart_any()` counts the bytes waiting. Ctrl-C stops a wait. `uart_init` again changes pins or speed |
| SPI | `spi_init(sck, mosi, miso, [khz], [mode])`, `spi_write(data)`, `spi_transfer(data)`, `spi_read(n, [fill])` | SPI3 master, default 1000 kHz (10 to 40 000) and mode 0 (0–3). Chip select is yours: a GPIO with `pin_write`. `spi_transfer` returns the bytes read while sending; `spi_read` sends `fill` (default 0) |
| Watchdog | `wdt_enable(timeout_ms)`, `wdt_feed()`, `wdt_disable()` | The RTC watchdog resets the whole board when it isn't fed in time. `sleep_ms` feeds it automatically every 100 ms; the `>>>` prompt doesn't, so after a script ends (an error, Ctrl-C) the board resets and runs `main.py` again |
| Clock | `rtc_set(seconds, [microseconds])`, `wifi_ntp(host, [timeout_ms])` (`wifi` only) | The wall clock behind `time.time()`, in seconds since 2000-01-01 UTC (MicroPython's ESP32 epoch). It starts at 2000-01-01 after a reset (no battery) and survives soft resets. `wifi_ntp` asks an NTP server (a name, looked up with the router's DNS server, or an IP address) and returns microseconds since 2000; `OSError` when it doesn't answer. Use them through `ntptime` and `machine.RTC` |
| System | `reset()`, `deepsleep([ms])`, `reset_cause()`, `stack_peak()`, `unique_id()`, `cpu_freq()`, `cpu_info()`, `cpu_bench(name, [pin])` | `reset_cause()` returns `PWRON_RESET`, `HARD_RESET`, `WDT_RESET`, `DEEPSLEEP_RESET` or `SOFT_RESET` (MicroPython's values). The firmware also prints the reset reason at boot. `deepsleep()`: the chip off but its RTC (microamps), until RESET or power; `deepsleep(ms)`: also woken `ms` later. Waking is a boot (`main.py` again), nothing of the script is kept. `stack_peak()`: the most bytes of the main stack used since its previous call (or boot), see [Stack budget](#stack-budget-measured-on-the-esp32). `unique_id()`: the chip's MAC address (6 bytes). `cpu_freq()`: the CPU clock in Hz (`CPU_MHZ`, 80 MHz by default) |
| Battery (`tft` only) | `battery_mv([samples])` | Battery voltage in mV: switches on the TTGO's divider (`ADC_EN`, GPIO14), reads GPIO34, doubles it, switches the divider off |
| TFT (`tft` only) | `cls()`, `color(r, g, b)`, `text(x, y, s)`, `rect(x, y, w, h)`, `backlight(on)` | `color` sets the text and fill color (0–255 per channel). `text` and `rect` draw at pixel positions. `WIDTH` and `HEIGHT` are 240 and 135 |

#### The `machine` module

MicroPython's hardware classes, so code from MicroPython tutorials runs unchanged:

```python
from machine import Pin, ADC, PWM, I2C, UART
import time

led = Pin(2, Pin.OUT)
button = Pin(0, Pin.IN, Pin.PULL_UP)
while button.value():               # until the BOOT button is pressed
    led.value(not led.value())
    time.sleep_ms(250)

adc = ADC(Pin(34), atten=ADC.ATTN_11DB)
print(adc.read_u16(), adc.read_uv())             # 0-65535, calibrated microvolts
servo = PWM(Pin(13), freq=50, duty_ns=1500000)   # 1.5 ms pulses
i2c = I2C(0, scl=Pin(22), sda=Pin(21), freq=400000)
print(i2c.scan(), i2c.readfrom_mem(0x68, 0x75, 1))
gps = UART(2, baudrate=9600, tx=17, rx=26, timeout=1000)
print(gps.readline())
```

It's Python ([`modules/machine.py`](micropython-esp32/modules/machine.py)) on top of the functions above, built into
the firmware as a *frozen module* (`Interpreter::with_frozen_modules`): imported like a file, without using the module
memory. A `machine.py` on the board's file system comes first, as in MicroPython. Cargo feature `machine` (on by default).

| Class | Supported |
|-------|-----------|
| `Pin(id, mode, pull, value=)` | `Pin.IN`, `Pin.OUT`, `Pin.OPEN_DRAIN`, `Pin.PULL_UP`, `Pin.PULL_DOWN`; `value([v])`, `on()`, `off()`, `toggle()`, `init(...)`, `pin()` / `pin(v)` |
| `ADC(pin, atten=)` | `read_u16()`, `read()` (12-bit), `read_uv()` (calibrated), `atten()`, `width()`; only `ATTN_11DB` and `WIDTH_12BIT` (others raise `ValueError`) |
| `PWM(pin, freq=, duty=, duty_u16=, duty_ns=)` | `freq([f])`, `duty([0-1023])`, `duty_u16([0-65535])`, `duty_ns([ns])`, `init(...)`, `deinit()`; up to 4 pins |
| `I2C(id, scl=, sda=, freq=)`, `SoftI2C(scl, sda, freq=)` | `scan()`, `readfrom()`, `writeto()`, `readfrom_mem()`, `writeto_mem()` (also `addrsize=16`); one bus (pins default to 22 and 21) |
| `UART(id, baudrate, tx=, rx=, timeout=)` | `write()`, `read([n])` (`None` when nothing came), `readline()`, `any()`, `init(...)`; id 1 or 2 (UART0 is the REPL), one at a time, 8N1 only; `UART(2)` defaults to tx 17, rx 16 |
| `SPI(id, baudrate, polarity=, phase=, sck=, mosi=, miso=)`, `SoftSPI` | `read(n, [write])`, `write()`, `init(...)`; one bus, 8 bits MSB first; MicroPython's default pins for ids 1 and 2 |
| `Pin.irq(handler=, trigger=)` | `handler(pin)` after an edge: `Pin.IRQ_RISING`, `Pin.IRQ_FALLING`, or both (`IRQ_RISING \| IRQ_FALLING`, the default); `irq(handler=None)` turns it off. Level triggers (`IRQ_LOW_LEVEL`, `IRQ_HIGH_LEVEL`) raise `ValueError` |
| `Timer(id, mode=, period=, freq=, callback=)` | `Timer.PERIODIC`, `Timer.ONE_SHOT`; `period` in ms (`tick_hz=` changes the unit) or `freq` in Hz; `init(...)`, `deinit()`; `callback(timer)`. Ids 0-3 (and -1), software timers |
| `WDT(timeout=)` | `feed()` |
| functions | `reset()`, `reset_cause()` and its constants, `unique_id()`, `freq()` (fixed when building: `CPU_MHZ`; another value raises `ValueError`), `lightsleep(ms)` (waits), `deepsleep([ms])` (only RESET wakes it, or `ms` later; waking is a boot) |

```python
from machine import Pin, Timer
import time

presses = 0
def pressed(pin):
    global presses
    presses += 1
Pin(0, Pin.IN, Pin.PULL_UP).irq(handler=pressed, trigger=Pin.IRQ_FALLING)   # the BOOT button

led = Pin(2, Pin.OUT)
blink = Timer(0, mode=Timer.PERIODIC, period=250, callback=lambda t: led.toggle())
while presses < 3:
    time.sleep_ms(100)           # callbacks run while the script sleeps
blink.deinit()
```

Pin interrupts and timer callbacks are *soft interrupts*, like MicroPython's default (`hard=False`; `hard=True` is
accepted and works the same): the interrupt (or the timer, in software) only records the event, and the callback runs
at the next statement, while the script sleeps (a sleep stops for it and goes on afterwards), or at the `>>>` prompt
when the script has ended (so a timer keeps going, as in MicroPython; not in the raw REPL Thonny uses). Callbacks
don't interrupt each other; an error in one is printed (`Unhandled exception in IRQ callback handler`) and the
script goes on; a soft reset (Ctrl-D) stops them all. Measured on the TTGO: a 50 ms timer fires 20 times in a
`sleep_ms(1000)`, a 100 Hz timer 50 times in a 500 ms busy loop, 5 pulses on a pin give 10 callbacks with both
edges; with a timer set, scripts run about 6 % slower (an event check per statement), without one at the same speed.

`machine.RTC()` keeps the time as on MicroPython's ESP32 port: `rtc.datetime()` is `(year, month, day, weekday,
hours, minutes, seconds, microseconds)`, `rtc.datetime((2026, 11, 26, 0, 7, 32, 0, 0))` sets it (the weekday is
ignored). The ESP32 has no battery for it: after a reset or power-up it starts at 2000-01-01 again, so set it from
NTP (`ntptime.settime()`) or keep another clock (a DS3231 module on I²C). It drifts a few seconds a day.

`machine.lscpu()` describes the board like Linux's `lscpu`: a dict with `Architecture`, `CPU(s)`, `Model name`,
`Revision`, `CPU MHz`, `Flags`, `Flash size`, `PSRAM size`, `Stack size`, the Python and Wi-Fi heaps, `MAC address`, `Board`, `Firmware`, `Commit`, `Build`,
`Reset cause` and more (sizes in bytes); `machine.lscpu(True)` prints it as a table instead (sizes in KiB/MiB). It's
not in MicroPython. The firmware's `cpu_info()` gives the dict itself (built in Rust; `lscpu` adds the Python heap). On the three boards it was tried on
(each matched what `espflash board-info` reads from the chip):

| | TTGO T-Display | Seeed XIAO ESP32-S3 | ESP32-C3 Super Mini |
|-|----------------|---------------------|---------------------|
| Architecture, CPU core | xtensa, Xtensa LX6 | xtensa, Xtensa LX7 | riscv32, RISC-V RV32IMC |
| Model name, Revision | ESP32, v1.1 | ESP32-S3, v0.2 | ESP32-C3, v0.4 |
| CPU(s), CPU max MHz | 2, 240 | 2, 240 | 1, 160 |
| Flags | fpu wifi bt ble | fpu wifi ble usb-jtag | wifi ble usb-jtag |
| Flash size, SRAM size | 16 MiB, 520 KiB | 8 MiB, 512 KiB | 4 MiB, 400 KiB |
| Stack size (Wi-Fi builds) | 102 KiB | 140 KiB | 115 KiB |

```text
>>> import machine
>>> machine.lscpu(True)
Architecture:      riscv32
Byte Order:        Little Endian
CPU(s):            1
Vendor ID:         Espressif
Model name:        ESP32-C3
CPU core:          RISC-V RV32IMC
Revision:          v0.4
CPU MHz:           80
CPU max MHz:       160
Flags:             wifi ble usb-jtag
Flash size:        4 MiB
SRAM size:         400 KiB
Stack size:        115 KiB
Python heap size:  32 KiB
Python heap free:  15 KiB
Wi-Fi heap size:   72 KiB
Wi-Fi heap free:   72 KiB
MAC address:       xx:xx:xx:xx:xx:xx
Board:             ESP32-C3 Super Mini (or another ESP32-C3)
Firmware:          0.1.0
Build:             full wifi
Uptime (ms):       4709
Reset cause:       soft reset
```

`machine.bench()` measures the board: a dict `{name with unit: value}`; `machine.bench(True)` prints it as a table.
Native tests (the firmware's `cpu_bench(name, [pin])`, in [`src/bench.rs`](micropython-esp32/src/bench.rs)) run
without the interpreter: integer and float arithmetic (f32 and f64 both, whatever the build's float), RAM and flash,
and pin toggles through esp-hal and straight through the GPIO registers. Python tests show what a script gets. The
GPIO tests use the board's LED pin, or `bench(gpio=2)`; `gpio=None` skips them. Each native test is a chain of
dependent operations (the compiler can't fold it) repeated until it runs 20 ms: it measures latency, the time code
waits for each result. About 3 s per run. Measured at 80 MHz (`CPU_MHZ` default) with the Wi-Fi builds:

| Test (80 MHz) | ESP32 (TTGO) | ESP32-S3 (XIAO) | ESP32-C3 (Super Mini) |
|---|---:|---:|---:|
| native i32 add (Mop/s) | 49.22 | 53.33 | 53.33 |
| native i32 mul (Mop/s) | 19.39 | 21.33 | 30.48 |
| native i32 div (Mop/s) | 8.09 | 8.19 | 3.88 |
| native i64 add (Mop/s) | 10.32 | 10.49 | 17.78 |
| native i64 mul (Mop/s) | 8.89 | 9.14 | 6.81 |
| native i64 div (Mop/s) | 0.6 | 0.61 | 0.37 |
| native count leading zeros (Mop/s) | 21.33 | 22.86 | 2.79 |
| native f32 add (Mop/s) | 18.28 | 19.39 | 0.85 |
| native f32 mul (Mop/s) | 18.28 | 19.39 | 0.62 |
| native f32 div (Mop/s) | 0.46 | 1.55 | 0.41 |
| native f32 sqrt (Mop/s) | 0.53 | 0.59 | 0.26 |
| native f32 sin (Mop/s) | 0.07 | 0.07 | 0.03 |
| native f64 add (Mop/s) | 1.62 | 1.57 | 0.66 |
| native f64 mul (Mop/s) | 0.81 | 0.83 | 0.35 |
| native f64 div (Mop/s) | 0.16 | 0.18 | 0.21 |
| native f64 sqrt (Mop/s) | 0.16 | 0.16 | 0.13 |
| native f64 sin (Mop/s) | 0.03 | 0.03 | 0.02 |
| native RAM write (MiB/s) | 235.3 | 234.8 | 149.9 |
| native RAM read (MiB/s) | 63.9 | 83.6 | 121.1 |
| native RAM copy (MiB/s) | 118.7 | 118.4 | 108.4 |
| native flash read, cached (MiB/s) | 51.9 | 83.6 | 7.6 |
| native GPIO toggle, esp-hal (M/s) | 3.62 | 3.18 | 5.38 |
| native GPIO toggle, register (M/s) | 9.7 | 10.16 | 11.64 |
| native GPIO read, register (M/s) | 7.44 | 5.12 | 12.31 |
| Python for loop (k/s), before the [statement cache](#statement-cache) | 11.0 | 12.7 | 12.4 |
| Python int math (x*3+i)%k (k/s) | 3.9 | 4.5 | 4.6 |
| Python float math y*a+b (k/s) | 4.0 | 4.6 | 4.7 |
| Python function call (k/s) | 3.4 | 3.8 | 3.9 |
| Python list append (k/s) | 4.0 | 4.5 | 4.5 |
| Python dict set (k/s) | 2.7 | 3.3 | 3.1 |
| Python str format (k/s) | 1.1 | 2.0 | 1.5 |
| Python pin_write (k/s) | 1.9 | 2.5 | 2.4 |
| Python Pin.value (k/s) | 0.7 | 0.9 | 0.9 |

What it shows:
* **Single precision FPU** (ESP32, S3): f32 add and mul are 20-30x faster than on the C3, which has no FPU (and
  doubles run in software everywhere: 10-20x slower than f32 on the Xtensa chips). `make flash FLOAT=32` gives
  scripts these f32 speeds (see [Single precision](#single-precision-float32)). Division: the S3's FPU has division
  steps the ESP32's lacks (3.4x faster). `sin` goes through libm, which reduces `sinf`'s argument in double precision.
* **Bit counting**: Xtensa has `NSAU` (count leading zeros in one instruction); RV32IMC has no bit-manipulation
  extension, so the C3 does it in software (8x slower).
* **Integers**: the C3's multiplier is faster (RISC-V M extension), its divider slower; 64-bit division is a
  software routine on all three (40-50x slower than 64-bit add).
* **Memory**: internal RAM moves 100-235 MiB/s at 80 MHz. Flash goes through a cache (32 KB or more on the ESP32 and
  S3, 16 KB for code and data together on the C3): the 16 KB that's read stays in the Xtensa chips' caches, not in
  the C3's, which then reads the flash itself (7.6 MiB/s).
* **GPIO**: a register write toggles a pin at about 10 MHz (5 MHz square wave), esp-hal's `Flex` at 3-5 MHz, a
  script's `pin_write` at 2.5 kHz and `Pin.value()` at about 1 kHz: for anything faster than a few kHz, use PWM or a
  bus (SPI, UART, I2C).
* **The interpreter**: 11-13 thousand empty loop passes a second, about 1000x below native code; the chip matters
  less than the interpreter. `CPU_MHZ=240` (160 on the C3) runs everything 2-3x faster.

The `*_into` methods fill a `bytearray` or a `memoryview` on one (a part of a buffer): `I2C.readfrom_into`, `I2C.readfrom_mem_into`, `UART.readinto(buf, [n])`
(the bytes read, `None` if none came), `SPI.readinto(buf, [write])` and `SPI.write_readinto(write_buf, read_buf)`
(the same length; it may be one buffer). `machine.deepsleep` is there on the ESP32s only (a board without it has no
such name). A bus or device that fails is `OSError(5)` (`[Errno 5] EIO`), as on MicroPython. Not there yet: level
triggers, `Signal`. The module takes 58 of the firmware's 96 function slots (112 on the C3, 128 on the S3), and each
method call runs Python code: `led.value(1)` takes 1.2 ms
on the ESP32 at 80 MHz (0.43 ms at 240 MHz), `pin_write(2, 1)` 0.27 ms (0.12 ms). Fine for blinking, sensors and
buses, too slow for bit-banging.

#### SSD1306 OLED displays and `framebuf`

`ssd1306` is MicroPython's driver for the small SSD1306 OLED displays (128x64, 128x32, 72x40, 64x48), frozen
into the ESP32, RP2040 and PC builds, over `machine`'s I2C or SPI:

```python
from machine import I2C
import ssd1306
oled = ssd1306.SSD1306_I2C(128, 64, I2C(0))      # address 0x3C (addr=0x3D for the other)
oled.fill(0)
oled.text('Hello', 0, 0)                          # 8x8 cells: 16 characters a line
oled.rect(0, 16, 128, 48, 1)
oled.show()                                       # sends the picture (5 ms in the driver)
```

`SSD1306_SPI(128, 64, spi, dc, res, cs)` takes three output `Pin`s. It draws with `framebuf`, built into the
interpreter (in Rust, the `full` level): `fill`, `pixel`, `hline`, `vline`, `line`, `rect`, `fill_rect`, `text`,
`scroll` and `blit` are its FrameBuffer's own methods (`oled.framebuf`), called without Python in between; the
driver adds `show`, `poweroff`, `poweron`, `contrast`, `invert` and `rotate`. On the ESP32 at 240 MHz a line of 16
characters takes 0.9 ms, a scroll 9-18 ms (the same in Python took 100 ms and 0.7 s). Importing it takes 13
function slots (the ESP32 has 96, `machine` 58), and building the display nests 4 Python calls (a board holds 7).

```python
import framebuf
icon = framebuf.FrameBuffer(bytearray(8), 8, 8, framebuf.MONO_VLSB)   # any bytearray (or a view of one)
icon.line(0, 0, 7, 7, 1)
oled.blit(icon, 60, 20)                           # with a transparent colour: blit(icon, x, y, 0)
```

`framebuf` has MicroPython's 1-bit formats: `MONO_VLSB` (a byte is 8 pixels down: SSD1306, SH1106), `MONO_HLSB`
and `MONO_HMSB` (8 across), and an optional stride. `text()` draws only the set pixels, in X11's 5x8 "fixed" font
(public domain, as embedded-graphics has it) in framebuf's 8x8 cells; characters outside ' '..'~' are '?'.
`scroll()` leaves what it uncovers as it was; `pixel(x, y)` off the buffer is `None`. Not here: the colour and grey
formats (`RGB565`, `GS2`, `GS4`, `GS8`), `ellipse`, `poly`, and classes derived from `FrameBuffer` (a driver keeps
one, as `ssd1306` does). Checked against the driver's earlier pure-Python drawing (itself checked against a pixel
model) over 1,600 random operations, and on a TTGO with a model of the bus; not yet with a display.

#### Keys typed while a script runs: `sys.stdin`

On the boards, `sys.stdin` reads what is typed on the console (USB) while a script runs, and `select` (also
`uselect`, frozen into the ESP32 and RP2040 builds) says whether a key is waiting:

```python
import sys, select
p = select.poll()
p.register(sys.stdin, select.POLLIN)
while True:
    if p.poll(0):                                 # a key pressed? (0: don't wait)
        key = sys.stdin.read(1)
        if key == 'q':
            break
    ...                                           # the rest of the loop
```

`sys.stdin.read(n)` waits for n characters (UTF-8 too), `read()` reads until Ctrl-D, `readline()` until Enter
(`'\r'` or `'\n'`, given as `'\n'`); up to 256 bytes a call, not echoed. Ctrl-C still stops the script. Every board
built on `micropython-port` has it (its REPL hands over the console's receive buffer). Tried on a TTGO: a key typed
while `poll(5000)` waited, `read(4)` with an `é`, `readline()`, `select.select()` timing out.

On a PC, `mpy-cli`'s `sys.stdin` is its stdin, the same bytes as `input()` (at `mpy-cli --repl`, what is sent after
the script, as on a board). A terminal hands them over at Enter, as for CPython. Input that ends (a pipe, a file,
Ctrl-D at a line's start) ends the reads as CPython's do: `read()` gives the rest, then every read gives `''`, and
`select` sees stdin readable. A wait takes about 2% of a core:

```sh
echo 'import sys; print(repr(sys.stdin.readline()), repr(sys.stdin.read()))' > r.py
printf 'one\ntwo\n' | mpy-cli r.py        # 'one\n' 'two\n'
```

#### The `network` module (Wi-Fi)

With `FEATURES=wifi` (`make flash FEATURES=tft,wifi` on the TTGO), MicroPython's `network.WLAN` connects the board to a
Wi-Fi network, with the same calls as on MicroPython's ESP32 port:

```python
import network, time

wlan = network.WLAN(network.STA_IF)
wlan.active(True)
print(wlan.scan())                       # [(b'my-network', b'\x..', 5, -68, 3, False), ...]
wlan.connect('your-network', 'your-password')
while not wlan.isconnected():
    if wlan.status() in (network.STAT_WRONG_PASSWORD, network.STAT_NO_AP_FOUND):
        raise OSError(wlan.status())
    time.sleep_ms(100)
print(wlan.ifconfig())                   # ('192.168.0.111', '255.255.255.0', '192.168.0.1', '8.8.8.8')
```

| Call | Does |
|------|------|
| `network.WLAN(network.STA_IF)` | The station (client) interface; `network.WLAN(network.AP_IF)` is the access point (see below) |
| `active([on])` | Starts or stops the radio; returns whether it's on. The first `active(True)` starts the Wi-Fi stack (93 ms) |
| `scan()` | `(ssid, bssid, channel, RSSI, security, hidden)` tuples, `ssid` and `bssid` as bytes, `security` an `AUTH_*` value; up to 120 ms per channel like ESP-IDF (0.5-1 s). The radio doesn't scan while the station is connecting (after `connect()`, or after `WLAN(AP_IF).active(...)` restarts the radio and the station reconnects): `scan()` waits for that, up to 5 s, then raises `OSError` (a wrong password keeps the station trying) |
| `connect(ssid, key)` | Starts connecting and returns, like MicroPython; DHCP follows. WPA2 or better (WPA3 too), or an open network with no key |
| `isconnected()`, `status()` | `True` once there's an IP address; `STAT_IDLE`, `STAT_CONNECTING`, `STAT_GOT_IP`, `STAT_WRONG_PASSWORD`, `STAT_NO_AP_FOUND`, `STAT_BEACON_TIMEOUT`, `STAT_ASSOC_FAIL`, `STAT_HANDSHAKE_TIMEOUT` (MicroPython's ESP32 values) |
| `status('rssi')` | Signal strength in dBm |
| `ifconfig()` | `(ip, netmask, gateway, dns)` from DHCP, `'0.0.0.0'` when not connected |
| `config('mac')`, `config('ssid')`, `config('hostname')`, `config(hostname=...)` | MAC address (bytes), the network, the host name (`network.hostname()` too) |
| `config('channel')`, `config(channel=n)` | The radio's channel; setting it works while the station isn't connected (for ESP-NOW, below) |
| `config('protocol')`, `config(protocol=bits)` | The station's 802.11 protocols, `MODE_11B MODE_11G MODE_11N MODE_LR` ORed (7, b/g/n, by default): ESP-IDF allows b, b/g, b/g/n (64 adds 802.11ax on the C6), each with or without `MODE_LR`, Espressif's long range mode, or `MODE_LR` alone. Kept while the station is turned off and on; a soft reset sets the default again. Only between ESP32s: an access point doesn't understand LR |
| `disconnect()` | Leaves the network |
| constants | `STA_IF AP_IF`, `STAT_*`, `MODE_11B MODE_11G MODE_11N MODE_LR`, `AUTH_OPEN AUTH_WEP AUTH_WPA_PSK AUTH_WPA2_PSK AUTH_WPA_WPA2_PSK AUTH_WPA2_ENTERPRISE AUTH_WPA3_PSK AUTH_WPA2_WPA3_PSK`, and `WLAN.IF_STA IF_AP SEC_*` |

Measured on the TTGO T-Display (80 MHz) with a WPA2 home network: the radio starts in 93 ms, a scan takes 0.5-1 s
(5-19 networks around), `connect()` to `isconnected()` takes 2.7-5.3 s with DHCP, a wrong password is reported
(`STAT_WRONG_PASSWORD`) after about 8 s and an unknown network (`STAT_NO_AP_FOUND`) after about 1.7 s. The board
answers pings from the network while a script runs or sleeps (39-139 ms round trips: it's polled every 100 ms); the
connection stays up across soft resets and Thonny sessions.

**Access point.** The board can also run its own Wi-Fi network, or both at once (`ApSta`: the access point then uses
the station's channel):

```python
ap = network.WLAN(network.AP_IF)
ap.config(ssid='my-board', key='change-me-123')    # WPA2 with a key, an open network without
ap.active(True)                                     # the board is 192.168.4.1
print(ap.ifconfig(), ap.status('stations'))         # (..), [(b'\x02\x00\x00\x00\x00\x01',)]: the devices joined
```

| Call (`AP_IF`) | Does |
|------|------|
| `active([on])` | Starts or stops the access point; the default name is `ESP_` and the end of its MAC address, open, channel 1 |
| `config(ssid=, key=, authmode=, channel=, hidden=, max_clients=)` | Also `essid=`, `password=`, `security=`; a `key` without `authmode` means `AUTH_WPA2_PSK` (8-63 characters), `AUTH_OPEN` without a key; channels 1-13; up to 8 devices. `config('ssid')`, `'channel'`, `'authmode'`, `'hidden'`, `'max_clients'`, `'mac'` read them back |
| `ifconfig()` | `('192.168.4.1', '255.255.255.0', '192.168.4.1', '0.0.0.0')` |
| `status('stations')`, `isconnected()` | `(mac,)` for each device joined; whether any has |

Devices that join get an address from a small DHCP server in the firmware (192.168.4.2 and up, 2-hour leases; the
board is their router, with no DNS). Tested on the TTGO with a Linux laptop: it found `my-board` (WPA2) and
`mpy-rs-open` (open) at full signal, got 192.168.4.2 from the board in a few seconds, and pinged it: 50/50 (2.8-27 ms
while the board waited in the raw REPL), 20/20 with 1400-byte packets; with the station connected to the home
network at the same time, the board answered on both (192.168.0.111 and 192.168.4.1) and the laptop's own wired
connection stayed its default route. `status('stations')` showed the laptop's MAC address while it was joined.

How it works ([`src/wifi.rs`](micropython-esp32/src/wifi.rs), [`modules/network.py`](micropython-esp32/modules/network.py)):
the driver is [`esp-radio`](https://crates.io/crates/esp-radio) (Espressif's Wi-Fi library) on the
[`esp-rtos`](https://crates.io/crates/esp-rtos) scheduler, both started by the first `active(True)`, and DHCP and IP
come from [`smoltcp`](https://crates.io/crates/smoltcp) (two interfaces, the station's with a DHCP client and the
access point's with the firmware's DHCP server). There's no background network task: the interfaces are polled when a
script calls `status()`, `isconnected()` or `ifconfig()`, while it sleeps, and while the REPL waits for input (also
the raw REPL, so the access point keeps serving under Thonny), but not while a script computes without sleeping.
`network` is a frozen Python module over the firmware's `wifi_*` functions (`wifi_connect(ssid, key)`,
`wifi_ap_config(...)`, ...). The driver gets fewer buffers than its defaults (6 + 12 receive, 12 transmit), sized
for a microcontroller with a few devices.

What Wi-Fi costs (the reason it's a feature, not in every build):

| | Without `wifi` | With `wifi` |
|-|---------------:|------------:|
| App image (TTGO) | 486 KB | 945 KB |
| IRAM | 51 KB | 103 KB (the driver's interrupt code) |
| Static RAM (main data RAM) | 23 KB | 93 KB (44 KB of the driver's 68 KB heap, the other 24 KB in `dram2`: 37 KB used with the station, 49 KB with the station and the access point, 55 KB at most with a device joined, pings and scans) |
| Main stack | 169 KB | 98 KB: 8 nested calls at the top level (the interpreter's most); 91 KB and 7 calls before the module memory went from 16 to 8 KB on radio builds (its `dram2` space holds 8 KB of the driver's heap now); the deepest case of `scripts/stack_budget.py` (methods, `with`, `try`, `**kwargs`, f-strings) used 82 KB before `RecursionError`, the same with the station and the access point on |
| Speed with Wi-Fi off / connected | | the same / 2 % slower (the scheduler's ticks) |

(Sizes: `make report` at 16cafdb, `FEATURES=tft` and `FEATURES=tft,wifi`; the heap's use was measured on the board
with an earlier build. The stack: on the TTGO with firmware 225fa42, `tft,wifi`, 2026-11-29; the hardware suite passed
75 of 75 checks there, 7 skipped. An earlier build had 102 KB of stack, what starting the REPL then needed; since
61c9afe a session starts with 15-27 KB less.)

The time over Wi-Fi, as on MicroPython:

```python
import ntptime, time
ntptime.host = 'pl.pool.ntp.org'   # default: pool.ntp.org; ntptime.timeout = 1 (seconds)
ntptime.settime()                  # sets the clock (UTC); OSError when no server answers
print(time.localtime())            # (2026, 11, 25, 23, 30, 6, 2, 329): UTC, the board has no time zone
```

The firmware looks names up with smoltcp's DNS client (the DNS server DHCP gave, or 8.8.8.8), then sends one SNTP
request. Measured on the TTGO: `settime()` takes 23-77 ms, an unknown name fails in 40 ms; about 1 query in 10 gets
no answer (UDP), and NTP servers ignore a repeat within a few seconds, so retry after a pause.

Not there yet: static addresses (`ifconfig((...))`). `network` takes 12 function slots, `time` and `ntptime` 2 each,
so a script using `machine`, `network` and `ntptime` has 27 of the 96 left.

#### Sockets, HTTP and MQTT over Wi-Fi

With `FEATURES=wifi` (and `espnow`), the firmware has MicroPython's `socket` (also `usocket`), `urequests` (also
`requests`; the PC port's: redirects, chunked bodies, `auth=`, `json=`), `json` (also `ujson`) and `umqtt.simple`
(micropython-lib's MQTT client API), over the same smoltcp interfaces as DHCP, DNS and NTP
(`micropython-esp32/src/wifi/sockets.rs`, `modules/socket.py`, `modules/umqtt_simple.py`):

```python
import network, socket, urequests
from umqtt.simple import MQTTClient
# (connect the station first, as above)
r = urequests.get('http://192.168.1.10:8000/data.json')
print(r.status_code, r.json())
c = MQTTClient('ttgo-1', '192.168.1.10')          # port 1883
c.connect()
c.publish('home/ttgo/battery', str(battery_mv()), retain=True)
srv = socket.socket()                             # a server: on the station's address and the
srv.bind(('0.0.0.0', 80))                         # access point's 192.168.4.1, whichever is on
srv.listen(2)
conn, addr = srv.accept()
```

* TCP clients and servers, UDP (`sendto`, `recvfrom`), `getaddrinfo`, `settimeout`/`setblocking`, `read`, `readline`,
  `readinto`, `recv_into`, `makefile`, `with`, and `select` (`poll()`, `select.select()`). A connection goes out on
  the interface its address is reached through: the access point's network (192.168.4.0/24) or the station's.
* Errors: `connect()` raises MicroPython's `ECONNREFUSED` (111), `ETIMEDOUT` (110) or `EHOSTUNREACH` (113; not
  connected); a non-blocking `recv()` with nothing there `EAGAIN` (11), and `read()`/`readline()`/`readinto()` give
  `None` (as MicroPython's streams; `umqtt`'s `check_msg()` relies on it); other failures and timeouts `OSError` 5.
* Memory: sockets share the 68 KB radio heap with the Wi-Fi driver, which keeps 44 KB with the access point on and
  takes each frame's buffer from what's left. A socket takes about 3 KB (1.5 KB each way: a full segment), and one is
  made only while 10 KB stay free for the driver's frames: about 4 sockets at once (a server's listening sockets
  count), then `MemoryError`. Without that margin (5.9 KB sockets at first) the driver dropped frames and transfers
  stalled. Closed connections say goodbye (FIN) in the background for up to 3 s, and go at once when memory is needed.
  A soft reset closes every socket.
* A server takes as many connections at once as it has sockets listening (`listen(backlog)`, 1 by default, up to 2
  on each interface, while memory allows): smoltcp resets the rest, so 6 parallel `curl`s got 2 answers; a browser's
  page and its favicon fit.
* Function slots: `socket` takes 28, `urequests` 17, `json` 8, `umqtt.simple` 14 of the 96; a script that also
  imports `machine` (60) runs out, so the examples use the board functions (`battery_mv()`) instead.
* No TLS (`https://`, MQTT over TLS) and no IPv6 here.

Checked on the TTGO (FERAL KOI, `FEATURES=tft,wifi`, 240 MHz) as an access point with a laptop joined (its Wi-Fi power
saving on, as a phone's): 64 KB received in 1.1 s (60 KB/s), sent in 1.0 s, echoed both ways in 1.7 s; a 100 KB
download as a client at 48 KB/s; an echo server's 1000 bytes back in 25 ms; UDP datagrams up to 1405 bytes both ways;
`readline()` over a line protocol; `urequests` GET with `.json()` and POST with `json=` to a PC's HTTP server; a QoS 1
MQTT round trip through Mosquitto; refused, unreachable, non-blocking and timed-out calls; `MemoryError` at the
limit (no panic); `scripts/web_server.py` (20 requests in 1.8 s) and `scripts/mqtt_sensor.py` (Home Assistant
discovery, backlight commands) against `curl` and Mosquitto. Not yet tried as a station on a router's network.

#### The `espnow` module (ESP-NOW), EXPERIMENTAL

With `FEATURES=espnow` (it turns `wifi` on too: `make flash FEATURES=tft,espnow` on the TTGO), MicroPython's `espnow`
sends short messages (up to 250 bytes) straight between boards: no access point, no IP, a few milliseconds per
message. The calls are those of MicroPython's ESP32 port:

```python
import network, espnow

sta = network.WLAN(network.STA_IF)
sta.active(True)                          # ESP-NOW needs an active interface
sta.config(channel=1)                     # the same channel on every board

e = espnow.ESPNow()
e.active(True)
peer = b'\x24\x0a\xc4\x12\x34\x56'        # the other board's sta.config('mac')
e.add_peer(peer)
print(e.send(peer, 'hello'))              # True: the peer acknowledged it
host, msg = e.recv(1000)                  # [None, None] after 1 s without a message
print(host, msg, e.peers_table)           # {mac: [rssi, ticks_ms]} of each board heard from
```

| Call | Does |
|------|------|
| `ESPNow()` | The ESP-NOW object (all of them share the one radio) |
| `active([flag])` | Turns ESP-NOW on or off (`OSError` when no `WLAN` is active); either way the peers and the messages waiting are dropped and the rate is 1 Mbps again, as is a soft reset |
| `add_peer(mac, [lmk], [channel], [ifidx], [encrypt])`, `mod_peer(...)`, `del_peer(mac)` | The peers: `lmk` a 16-byte key (encrypted when given), `channel` 0 for the current one, `ifidx` 0 the station's interface, 1 the access point's. Broadcasting needs the peer `b'\xff' * 6`, as on MicroPython. Up to 20 peers, 6 encrypted |
| `get_peer(mac)`, `get_peers()`, `peer_count()` | `(mac, lmk, channel, ifidx, encrypt)`; those of every unicast peer; `(total, encrypted)` |
| `send(mac, msg, [sync])`, `send(msg)` | `msg` a str or bytes. With `sync` (the default) waits for the peer's acknowledgement and returns whether it came (a broadcast always succeeds); `send(msg)` goes to every unicast peer. `OSError` for a MAC address that isn't a peer |
| `recv([timeout_ms])`, `irecv(...)` | `[mac, msg]` of the oldest message, or `[None, None]` when `timeout_ms` passes (0: don't wait, negative: forever, default `config('timeout_ms')`, 5 minutes). Waits with `sleep_ms`: Ctrl-C, the watchdog, `Pin.irq`/`Timer` callbacks and Wi-Fi go on meanwhile |
| `any()`, `peers_table`, `stats()` | Whether a message is waiting; each sender's signal and time; `(tx_pkts, tx_responses, tx_failures, rx_packets, rx_dropped)` |
| `config(timeout_ms=)`, `config(rate=)`, `set_pmk(pmk)` | `recv()`'s default wait; the transmit rate (ESP-NOW on), as ESP-IDF's `wifi_phy_rate_t` numbers like on MicroPython: 0 1 Mbps (the default), 11 6 Mbps, 12 54 Mbps, 16-31 (16-35 on the C6) the 802.11n MCS rates, 41/42 long range 250/500 kbps (`OSError` unless the station has `MODE_LR`, below); write-only, as on MicroPython; the primary master key (16 bytes) |
| constants | `MAX_DATA_LEN KEY_LEN MAX_TOTAL_PEER_NUM MAX_ENCRYPT_PEER_NUM` |

**The channel.** Boards hear each other only on the same channel. `WLAN(STA_IF).config(channel=n)` (with this
feature or `wifi`) sets the station's while it isn't connected; a connected station is on its access point's channel
(`config('channel')` tells which), so a board that is also on Wi-Fi needs its peers on that channel.

How it works ([`src/espnow.rs`](micropython-esp32/src/espnow.rs), [`modules/espnow.py`](micropython-esp32/modules/espnow.py)):
esp-radio sets ESP-NOW up with Wi-Fi (its `esp-now` feature), and the firmware keeps it next to the `WLAN`
interfaces; `espnow` is a frozen Python module over the `espnow_*` functions. Received messages wait in the driver's
queue of 10 (the oldest is dropped beyond that), and `recv()` polls it every millisecond. `espnow` takes 8 function
slots (the thin calls are the firmware's functions as `staticmethod`s): a script with `machine`, `network` and
`espnow` has about 20 of the ESP32's 96 left. What it costs on top of `wifi` (TTGO, `make report`): 23 KB of app
image (969 KB), 0.2 KB of static RAM and of main stack (90.6 KB left); the messages waiting take up to about 3 KB of
the driver's heap.

`config(rate=)` calls the driver's `esp_wifi_config_espnow_rate` itself: esp-radio 0.17's `set_rate` takes a
`WifiPhyRate` numbered without ESP-IDF's gap at 4, so from `Rate2mS` on it would set the wrong rate.

**Long range (LR).** Espressif's long range mode trades speed for range (more sensitive receivers, Espressif
says up to about 1 km in the open); both boards need it:

```python
sta.config(protocol=network.MODE_11B | network.MODE_11G | network.MODE_11N | network.MODE_LR)
e.config(rate=41)                         # 250 kbps (42: 500 kbps); after e.active(True)
```

`MODE_LR` alone keeps the board off ordinary Wi-Fi. A 200-byte broadcast on the TTGO (240 MHz) takes 5.2-5.9 ms at
rate 0 (1 Mbps, the default), 3.5-3.8 ms at 11 (6 Mbps), 3.1 ms at 12 (54 Mbps), 7.6 ms at 42 and 12.6 ms at 41.
The protocol is ESP-IDF's `esp_wifi_set_protocol`, set again after each of esp-radio's `set_config` (which puts its
own back). Range with LR not measured yet. The driver keeps a rate until Wi-Fi is deinitialized, so `active()` and a
soft reset set 1 Mbps again: a test left a TTGO sending at rate 41, which the other TTGO (without `MODE_LR`) never
heard, while it still heard the other one.

Not there: iterating over an `ESPNow` object (`for mac, msg in e`: the interpreter has no `__iter__`), `recvinto()`
(not written yet), `rxbuf=` (accepted, ignored), and counting dropped messages (`rx_dropped` is 0). A `send(..., sync=False)` followed at once by a synchronous one can report the first one's
result. Status: built for the four chips and checked against a mock radio (`tests/espnow_module.rs`). On one TTGO
(80 MHz): a broadcast takes 7.8 ms, a unicast to a board that isn't there returns `False` after the driver's retries
(105 ms). Between two TTGOs (240 MHz, VIBE RADAR below, on a desk): they found each other 212 ms after starting,
every acknowledged unicast came back (4.9-16.7 ms, 6.6 ms on average), the RSSI was -40 dBm one way and -44 dBm the
other. That run found the RSSI coming out positive (209 for -47 dBm: esp-radio hands the driver's signed 8-bit field
over zero-extended); `recv()` and `peers_table` give it signed. Not yet run on boards: encrypted peers, ESP-NOW next to
a connected station, the S3, C3 and C6; [`scripts/espnow_chat.py`](micropython-esp32/scripts/espnow_chat.py) is the
test for those.

**VIBE RADAR** ([`scripts/vibe_radar.py`](micropython-esp32/scripts/vibe_radar.py)): a demo of what ESP-NOW and a
radio's signal strength can do, for two boards running the same script. Each gets a name from its MAC address
(`FERAL KOI`, `COZY AXOLOTL`, ...), they find each other with broadcast hellos, then ping each other 4 times a second
with acknowledged unicasts that also carry the RSSI each one hears. The distance comes from the log-distance path loss
model, `d = 10 ** ((RSSI at 1 m - RSSI) / (10 * n))`, on the RSSI of both directions, smoothed:

| TTGO | Does |
|------|------|
| `L` | Next screen: RADAR (a sweeping radar with the friend's blip on a log scale, the distance, a "vibe" from BESTIES to BARELY THERE, WARMER / COLDER for hot & cold, signal bars), SCOPE (the RSSI of the last 30 s, its jitter, the 1 m level), STATS (RSSI both ways and their asymmetry, ACK rate and times, packets, the model and the range it predicts at -90 dBm) |
| hold `L` | Calibrate: hold the boards 1 m apart for 3 s; saved in `vibe.cfg` (a level outside -80..-20 dBm, or fewer than 5 pings, isn't saved) |
| `R` | BOOP: the friend's screen flashes pink with your name |
| hold `R` | The environment: the path loss exponent `n`, 2.0 OPEN AIR, 2.7 INDOOR, 3.5 THRU WALLS |
| hold `L` and `R` | LONG RANGE on/off: Espressif's LR mode, 250 kbps instead of 1 Mbps (`LR` in the title bar); the friend switches too, a board without a display follows it. Both boards always listen with `MODE_LR`, so they hear each other at either rate; saved in `vibe.cfg` |

On a board without a display it runs headless: the LED blinks faster the closer the friend is, BOOT boops (hold:
calibrate), and a status line goes to the serial port every 2 s. Measured on the TTGO at 240 MHz: a radar frame takes
38-41 ms, the stats 46 ms, the scope 144 ms; the loop runs about 30 times a second (27 with a friend to ping). Two
TTGOs side by side on a desk: 0.78 m, SAME DESK, before any calibration.
What it shows on the way: RSSI is noisy and differs between the two directions (antennas, how the boards are held),
the MAC-level ACK is the link's real quality, and beyond 1 m the exponent `n` decides the distance, so treat it as a
vibe, not a tape measure.

#### The `bluetooth` module (BLE scanning), EXPERIMENTAL

With `FEATURES=ble` (`make flash FEATURES=tft,ble THONNY=1` on the TTGO; on the ESP32 and the ESP32-S3, not the C3 and
C6 yet; Wi-Fi and BLE together: `FEATURES=coex`, ESP32-S3 only, see below),
MicroPython's `bluetooth` module scans for Bluetooth LE devices and advertises, with the calls of MicroPython's ESP32
port:

```python
import bluetooth, time

ble = bluetooth.BLE()
ble.active(True)

def irq(event, data):
    if event == 5:                                  # _IRQ_SCAN_RESULT
        addr_type, addr, adv_type, rssi, adv_data = data
        print(bytes(addr).hex(), rssi, adv_data)
    elif event == 6:                                # _IRQ_SCAN_DONE
        print('scan done')

ble.irq(irq)
ble.gap_scan(4000, 30000, 30000, True)              # 4 s, always listening, asking for scan responses
time.sleep_ms(4500)                                 # the handler runs meanwhile
print(ble.config('mac'))                            # (0, b'\xfa\xb3\xb7\xa1\x7f\x8d'): the address it advertises with

ble.gap_advertise(500000, b'\x02\x01\x06\x05\x09TTGO')  # "TTGO" every 0.5 s (resp_data=...: the scan response)
ble.gap_advertise(None)                             # stop
```

* `gap_scan(duration_ms, interval_us=1280000, window_us=11250, active=False)` as on MicroPython: 0 scans until
  `gap_scan(None)`. Each device is reported once per scan (the controller filters duplicates, so a busy room can't
  fill the queue): scan again for fresh RSSI values. A scan response (names often come in those) is reported as
  `adv_type` 4. `addr` and `adv_data` are bytes (MicroPython gives memoryviews; `bytes(x)` works on both).
* The handler runs between the script's statements and while it sleeps, like a `Pin.irq` callback;
  `machine.disable_irq()` holds the callbacks back (while drawing, say) until `machine.enable_irq(state)`.
* `gap_advertise(interval_us, adv_data=None, resp_data=None, connectable=True)`: up to 31 bytes each; `None` data
  keeps the last call's, a `None` interval stops. Advertising is non-connectable here (`connectable` is taken and
  ignored: no connections yet), every 100 ms at the most often (the shortest interval for that kind). It can go on
  while the board scans.
* `config('mac')`: the controller's address once BLE is on (Read BD_ADDR; esp-radio's, e.g. `fa:b3:b7:a1:7f:8d` on a
  TTGO whose Wi-Fi MAC is `f8:b3:b7:a1:7f:8c`), before that ESP-IDF's guess (the base MAC + 2).
* As a central (MicroPython's events 7-19): `gap_connect(addr_type, addr, scan_duration_ms=2000)`,
  `gap_disconnect(conn)`, `gattc_discover_services(conn, uuid=None)`, `gattc_discover_characteristics(conn, start,
  end, uuid=None)`, `gattc_read(conn, handle)`, `gattc_write(conn, handle, data, mode=0)`, notifications and
  indications (18, 19); `bluetooth.UUID` (16-bit, 128-bit from a string or bytes; `==` with a UUID or an int, `repr`).
  One connection and one GATT operation at a time (a second one before the first's `_DONE` event: `OSError`), values up
  to 22 bytes (ATT's default MTU), no pairing (refused), no GATT server and no connectable advertising yet.

```python
def irq(event, data):
    if event == 7:   conn = data[0]; ble.gattc_discover_services(conn)        # connected
    elif event == 9: print('service', data[1], data[2], data[3])             # (conn, start, end, UUID)
    elif event == 15: print('value', bytes(data[2]))                         # a read's value

ble.gap_connect(1, b'\xe9\xe2\x75\x50\x1d\x82')                            # a MetaWear's random address
```
* Memory: the ESP32's Bluetooth controller keeps 64 KB of data RAM, and its driver a 22 KB heap (15.9 KB used after a
  scan, `lscpu()`'s BLE heap; all of it in `dram2`), so the stack is 92 KB: 7 nested Python calls (a call takes 5.7 KB
  of stack). Keep handlers flat. Radio builds keep 8 KB (not 16) for imported `.py` modules' source.

Wi-Fi and Bluetooth in one build: `make flash CHIP=esp32s3 FEATURES=coex` (esp-radio's coexistence: the radios take
turns on the antenna; `network` and `bluetooth` both there, 94 KB of stack). The ESP32 can't: its Bluetooth controller
keeps 64 KB of data RAM, which next to the Wi-Fi driver's 68 KB heap would leave about 34 KB of stack, less than a
script at the top level already takes (and its IRAM overflows by 3 KB), so `coex` stops the build there with that
reason; use separate `wifi` and `ble` builds. The S3 build is EXPERIMENTAL: it builds (CI too), not run on a board yet.
On the C3 and C6, `ble` stops the build: esp-radio 0.17's Bluetooth there needs functions its Wi-Fi side provides.

Checked against a MbientLab MetaWear (MetaMotionR) from FERAL KOI: connected in under a second, 5 services (GAP, GATT,
Battery, Device Information, MbientLab's own 128-bit one), the characteristics of the battery and device information
services read: battery 97 %, `MbientLab Inc`, model `5`, serial `00F111`, hardware `0.1`, firmware `1.3.3`; a write
with response (its battery level's notifications on: `01 00` read back), a UUID filter, `OSError` for a second
operation while one runs, a connection to an address nobody has (event 8 with handle 65535 after 1.5 s),
`active(False)` while connected and a new connection after it, a scan after all that.

How it works (`micropython-esp32/src/ble.rs`, `ble_gatt.rs`): esp-radio gives the controller's HCI, and the firmware speaks the few
commands a scan needs (Reset, Set Event Mask, LE Set Scan Parameters, LE Set Scan Enable) and parses the LE
Advertising Reports into a queue of 32; the frozen `bluetooth.py` wraps the flat `ble_*` functions, and
`machine._event` hands the reports to the handler (event 200). Found on the way: once the controller has started, the
ESP32's UART0 RX interrupt stops coming (typed input and Ctrl-C were lost while output went on), so the firmware sets
it up again right after.

**BLE scanner** ([`scripts/ble_scanner.py`](micropython-esp32/scripts/ble_scanner.py)): a TTGO app in the Wi-Fi
scanner's style. It scans for 5 s at the start and lists the devices strongest first with their name (from the
advertisement or the scan response), signal bars, RSSI and maker (the manufacturer data's company: Apple, Microsoft,
Samsung, Google, Xiaomi...). Like the Wi-Fi scanner, the screen then changes only on a button: hold `R` for a new
scan. From a device's details, hold `R` to connect: the app shows what the device says about itself over GATT (its name,
maker, model, firmware, hardware and serial from Device Information, the battery level, temperature and humidity from
Environmental Sensing, and its services). An MbientLab MetaWear shows its sensors live, through MetaWear's own command
protocol on its `326a9000` service: an overview (battery level and voltage, chip and board temperatures, pressure, light,
and x, y, z of the accelerometer, gyroscope and magnetometer as numbers), then a page each for the accelerometer (g),
gyroscope (deg/s) and magnetometer (uT) with x, y, z bars. On a MetaWear, `L` is the next page (hold: previous) and `R`
goes back. The sensors stream at 12.5 Hz (accelerometer), 25 Hz (gyroscope), 10 Hz (magnetometer) and 1 Hz (pressure,
light); temperatures and battery are asked for every 5 s; all are switched off again on the way back.

The app is written for the BLE firmware's limits, measured on the TTGO: 512 heap objects (`machine` and `bluetooth`
keep 246; each string kept in a tuple or dict is an object of its own, so names are one string, split when needed),
128 variable slots for globals and the locals of the calls running, room for 20 functions next to the modules, and
about 7 nested calls of stack. While connected it takes no callbacks: it reads the events itself with `ble_event()` (a
callback on top of the connection's calls ran out of stack: RecursionError on the screen, found with the real buttons;
now the stack peaks at 71 of 92 KB).

| TTGO | Does |
|------|------|
| `L` | Next device (hold: previous) |
| `R` | Details: name, RSSI, bars, address and its type, maker, advertising type (again: back to the list) |
| hold `R` | Scan again (5 s): a new list; in the details of a connectable device: connect (any button: back); of a thermometer: the thermometers view |

Checked on FERAL KOI (TTGO, 240 MHz): 12-15 devices in a flat (Xiaomi and ATC thermometers, a MetaWear sensor, a
Govee light, Apple and Google devices), 45 scans in 3.5 minutes without an error; after them 192 heap objects and 23.7
KB free. (That was the first version, which rescanned and redrew every 4 s; since 2026-12-10 a scan runs only at the
start and on a held `R`: on the board one redraw in 12 s, the radio idle after the scan, 9-10 devices per scan.)
Connected on FERAL KOI: a MetaMotion R (MbientLab Inc, firmware 1.3.3, battery 97 % 3.90 V, chip 19.0 C, board 20.8 C,
the accelerometer 155 updates in 15.5 s; stack peak 79 of 92 KB), a Xiaomi LYWSD03MMC (miaomiaoce.com, firmware
1.0.0_0130, battery 99 %), and an address nobody has ("did not answer" after 3 s). The MetaWear's sensors (on the board,
with the buttons simulated): pressure 990.8 hPa, light 18 lx, chip 20.0 C, board 21.6 C, battery 96 % 3.89 V,
acceleration 0.07 / -0.07 / -1.00 g lying still, rotation about 0.2 deg/s, field 76 / -24 / 10 uT (uncalibrated); the
overview redrawn ~33 times and each bar page ~25 times in 20 s, 4 runs in a row without an error (stack peak 84 KB).

Thermometers in the scanner: Xiaomi LYWSD03MMC and MHO-C401 sensors show their temperature and humidity in the list
(instead of the maker) and in their details once read. With ATC or pvvx custom firmware they come with every scan
(service data 0x181A, or BTHome v2: pvvx's firmware can send either); stock firmware encrypts its advertisements, so those are read over GATT: connect, read
characteristic `ebe0ccc1` (service `ebe0ccb0`: 5 bytes, temperature in 0.01 C, humidity in %, battery in mV),
disconnect. In a thermometer's details, hold `R` for the thermometers view: all of them, strongest first, 5 to a page,
one row each with the address' end, how old the reading is, temperature, humidity, a battery gauge with % and volts.
It reads the page's stock ones one after another, again every 30 s (`L`: next page, which is read at once, or with one
page read now; hold `L`: read now; `R`: back), and between the rounds scans for the custom-firmware ones'
advertisements. The battery % is worked out from the voltage (2.2 to 3.1 V, as ATC's firmware does): the stock
firmware's battery level says 99-100 % whatever the voltage. A link far away often drops right after connecting, so
each sensor gets a second try. Checked on FERAL KOI with 5 LYWSD03MMC around (4 stock, 1 ATC; -61 to -89 dBm): all 5
read in each round, a round 7-12 s (the first looks up the characteristic's handle), 24.2 / 20.3 / 20.6 / 22.4 C, 45-51
%, 2.79-2.95 V; stack peak 75 of 92 KB. Pages checked with 2 rows a page (3 pages: each `L` read the new page, then back
to the first), BTHome against pvvx-style packets (25.06 C, 50 %, 100 %; a packet with only the voltage adds it). The
app is now 42 KB: `tools/mpy.py save` stores it without its comments (31 KB; the board keeps 32704 bytes a file, and
`save` soft-resets first: the stopped script's memory left no room to write one this big). It also has to stay within 20 functions: a sort's `lambda` key and a
function for the rows were 2 too many with the test's simulated buttons (MemoryError), so the list is sorted by
insertion and the rows are drawn in the view's loop.

**BLE thermometers** ([`scripts/ble_thermometers.py`](micropython-esp32/scripts/ble_thermometers.py)): the
temperature, humidity and battery of the sensors around, 3 to a page, read from their advertisements (nothing to pair,
and the sensors keep their batteries). It reads the formats most cheap sensors send:

| Format | Where it comes from | Sent as |
|--------|---------------------|---------|
| ATC1441 | Xiaomi LYWSD03MMC and others with the ATC firmware | service data 0x181A, 13 bytes |
| pvvx | the same sensors with pvvx's firmware (custom format) | service data 0x181A, 15 bytes |
| BTHome v2 | pvvx's firmware, Shelly, ESPHome... (unencrypted) | service data 0xFCD2 |
| Xiaomi MiBeacon | older Xiaomi sensors (LYWSDCGQ, unencrypted) | service data 0xFE95 |
| Govee | H5072, H5075, H5101... | manufacturer data 0xEC88 |

A sensor with Xiaomi's stock firmware (a LYWSD03MMC as it's sold) sends its values encrypted with a key of its own,
so it shows as "Xiaomi, encrypted" (flashing it with the ATC/pvvx firmware, from a browser, makes it readable:
pvvx's [TelinkMiFlasher](https://pvvx.github.io/ATC_MiThermometer/TelinkMiFlasher.html) page in Chrome or Edge, which
talks to the sensor over Web Bluetooth: Connect, Do Activation, then the custom firmware's OTA; the stock firmware can
be flashed back the same way).
Readings a nice!nano relays from farther away ([`ble_relay.py`](micropython-nrf52/scripts/ble_relay.py): pvvx frames
with the sensor's MAC, from an address of their own) show under the sensor, marked "relay"; a sensor heard directly in
the last two scans keeps its own reading: [Two boards together](#two-boards-together-a-ble-thermometer-relay-nicenano--ttgo).
`L` turns the page (hold: back), `R` switches Celsius / Fahrenheit, hold `R` shows or hides the sensors without
readable values. Checked on FERAL KOI: ATC_E97699 at 21.7-21.8 °C, 44 %, 83 % (2.95 V) and four stock LYWSD03MMC,
33 scans in 3 minutes without an error; the decoders also against pvvx, BTHome, MiBeacon and Govee packets
(`tests/bluetooth_module.rs`, the app's own code).

**BLE beacon** ([`scripts/ble_beacon.py`](micropython-esp32/scripts/ble_beacon.py)): the TTGO advertises itself as a
[BTHome v2](https://bthome.io) sensor, so Home Assistant, phone apps (nRF Connect, BTHome) and the thermometers app
on another TTGO read it without pairing: its battery voltage and %, how many times `L` was pressed (a count, and a
button event with each press), a new packet id with each change; the name (`TTGO 7f8d`, the end of its address) in
the scan response. `R` turns advertising off and on. Checked from a laptop (BlueZ, `bluetoothctl`): `TTGO 7f8d`,
public address `FA:B3:B7:A1:7F:8D`, service data `0000fcd2-...`: `40 00 04 01 64 09 02 0c 52 11` (packet 4, 100 %,
2 presses, 4434 mV on USB), which the thermometers app's decoder reads the same (`tests/bluetooth_module.rs`).

#### Modules

| Module | Builds | Contents |
|--------|--------|----------|
| `machine` | both | MicroPython's hardware classes, see [The `machine` module](#the-machine-module) |
| `network` | `wifi` | Wi-Fi: `network.WLAN`, see [The `network` module](#the-network-module-wi-fi) |
| `time` | both | `sleep(s)` (also a float: `sleep(0.5)`), `sleep_ms(ms)`, `sleep_us(us)`, `ticks_ms()`, `ticks_us()`, `ticks_diff(new, old)`, `ticks_add(t, delta)`, `time()`, `time_ns()`, with MicroPython's names, so `import time; time.sleep_ms(100)` works as on MicroPython. At the `full` level also `gmtime([secs])`, `localtime([secs])` (the same: no time zone) and `mktime(tuple)`, native (`micropython_rs::calendar`, about 0.3 ms a call on an ESP32-S3 at 80 MHz instead of 29 ms in Python). `time()` counts seconds since 2000-01-01 UTC, MicroPython's ESP32 epoch |
| `ntptime` | `wifi` | `settime()`, `time()`, `host`, `timeout`: the clock from an NTP server |
| `socket`, `urequests`, `json`, `umqtt.simple` | `wifi` | TCP and UDP sockets, HTTP, JSON, MQTT: see [Sockets, HTTP and MQTT over Wi-Fi](#sockets-http-and-mqtt-over-wi-fi) |
| `gc` | both | `collect()`, `mem_free()`, `mem_alloc()`, `objects_free()` (free object-table entries, not in MicroPython), `enable()`/`disable()`/`isenabled()` (collection is always on) |
| `display` | `tft` | Drawing on the 240 × 135 TFT. See below |
| `buttons` | both | Debounced button events with short and long presses. TTGO: `LEFT` = GPIO0, `RIGHT` = GPIO35; generic build: `LEFT` = BOOT button (GPIO0) |

```python
import display
from display import WIDTH, HEIGHT, rgb

display.fill(display.BLACK)
display.rect(0, 0, WIDTH, HEIGHT)                            # color is optional: WHITE
display.line(0, 0, WIDTH - 1, HEIGHT - 1, display.RED)
display.fill_circle(120, 67, 30, rgb(255, 128, 0))
display.fill_triangle(170, 120, 230, 120, 200, 70, display.MAGENTA)
display.text(8, 120, 'hello', display.YELLOW, display.BLUE)  # text color, background
```

| `display` function | Draws |
|--------------------|-------|
| `fill(color)` | The whole screen. Also moves the console cursor to the top |
| `backlight(on)` | Backlight off (0) or on (1); the picture stays. It's on again when a script ends |
| `sleep()` | Backlight off and the ST7789 asleep (its `SLPIN`), before `machine.deepsleep()`; `backlight(1)` wakes it (120 ms) |
| `pixel(x, y, [color])` | One pixel |
| `line(x0, y0, x1, y1, [color])`, `hline(x, y, w, [color])`, `vline(x, y, h, [color])` | Lines |
| `rect(x, y, w, h, [color])`, `fill_rect(...)` | Rectangle outline / filled |
| `circle(x, y, r, [color])`, `fill_circle(...)` | Circle around (x, y) with radius r |
| `triangle(x0, y0, x1, y1, x2, y2, [color])`, `fill_triangle(...)` | Triangle outline / filled |
| `text(x, y, s, [color], [bg])` | Text in the 6 × 10 font, top-left corner at (x, y) |
| `rgb(r, g, b)` | Returns the RGB565 color for 0–255 components |
| `number(x, y, n, [color], [bg])` | Draws an integer (no `str()` needed) and returns its width in pixels |
| `font(size)` | Font for `text` and `number`: 1 = 6 × 10 (default), 2 = 8 × 13, 3 = 10 × 20 pixels |
| `number_width(n)`, `text_width(s)`, `font_height()` | Sizes in the current font, for centering and right-aligning |

```python
display.font(3)
w = display.number_width(total)
display.number(display.WIDTH - 4 - w, 10, total)   # right-aligned big number
```

`buttons` functions:

| Function | Returns |
|----------|---------|
| `wait([timeout_ms])` | The next event, waiting for it; `NONE` after `timeout_ms`. Ctrl-C stops it, and it feeds the watchdog |
| `get()` | The next event, or `NONE` right away |
| `pressed(button)` | 1 while `LEFT` or `RIGHT` is held down |

Events: `LEFT` / `RIGHT` for a short press (sent on release), `LEFT_LONG` / `RIGHT_LONG` once a button has been held
for `LONG_MS` (600 ms, sent while still held; no short event follows). Readings must be stable for 20 ms (debouncing),
and up to 8 events wait in a queue.

```python
import buttons
while True:
    event = buttons.wait()
    if event == buttons.LEFT:
        print('left')
    elif event == buttons.RIGHT_LONG:
        break
```

* Colors are RGB565 integers, like MicroPython's `st7789` drivers. The constants are `BLACK`, `WHITE`, `RED`, `GREEN`,
  `BLUE`, `YELLOW`, `CYAN`, `MAGENTA`, `ORANGE` and `GRAY`, plus `WIDTH` and `HEIGHT`. The color defaults to `WHITE`.
* Shapes may extend past the screen edges; drawing is clipped. Coordinates and sizes beyond ±4096 raise `ValueError`,
  so a typo like `circle(0, 0, 10**9)` can't keep the board busy.
* Timings on the TTGO: full-screen `fill` 22 ms, a full diagonal line under 1 ms, 20 lines from a script loop 132 ms
  (mostly the interpreter loop).
* The console text and the drawing share the screen: `print()` output scrolls over drawings, so call `display.fill()`
  first and draw after printing.
* The older flat functions (`cls`, `color`, `text`, `rect`, `backlight`) still work.

Constants: `OUT`, `IN`, `IN_PULLUP`, `IN_PULLDOWN`, `HIGH`, `LOW` and the `*_RESET` values in both builds;
`LED` (2) and `BOOT_BUTTON` (0) in the generic build; `BUTTON_L` (0), `BUTTON_R` (35), `BAT_ADC` (34) and `ADC_EN` (14) on the TTGO.

**Pins scripts may use.** Anything else raises `ValueError`, which protects the flash chip, the serial console and the pins the firmware owns:

| Build | Allowed GPIOs | Reserved |
|-------|---------------|----------|
| Generic | 0, 2, 4, 5, 12–19, 23, 25–27, 32, 33, 35 | 1/3 (UART0 console), 6–11 (flash), 21/22 (I²C), 34/36/39 (ADC) |
| TTGO T-Display | 0, 2, 12–15, 17, 25–27, 32, 33, 35 | as above, plus 4, 5, 16, 18, 19, 23 (display) |

GPIO34–39 are input-only on the ESP32, so `pin_mode(35, OUT)` raises `ValueError`.

```python
# Blink until the BOOT button is pressed, with a watchdog in case the loop hangs
wdt_enable(2000)
pin_mode(BOOT_BUTTON, IN_PULLUP)
while pin_read(BOOT_BUTTON) == 1:
    pin_toggle(LED)
    sleep_ms(250)          # also feeds the watchdog
wdt_disable()
print('stopped after', ticks_ms(), 'ms')
```

### Implementation details

#### Firmware layout

| File | Purpose |
|------|---------|
| `micropython-esp32/src/bin/main.rs` | Entry point. Each board has a `#[cfg(feature = ...)]` `main()`, a `HardwareBridge` adding its own functions on top of `Board`, and its function and constant tables |
| `micropython-esp32/src/board.rs` | `Board`: time, GPIO, ADC, PWM, I²C, watchdog and reset functions for every build, the `time` module, and the `board_functions!` and `board_constants!` table macros |
| `micropython-esp32/src/serial_console.rs` | `EspSerialOut`, an `Output` that writes `print()` text to USB/UART with `esp_println` |
| `micropython-esp32/src/tft_console.rs` | `TftConsole`: the scrolling text console and drawing primitives on the ST7789 (only compiled with `tft`) |
| `micropython-esp32/src/display_module.rs` | The `display` module: its function table, constants and argument checks (only compiled with `tft`) |
| `micropython-esp32/src/buttons.rs` | The `buttons` module: debouncing, short/long press detection and the event queue |
| `micropython-esp32/src/repl.rs` | The REPL: boot script, line editing, blocks, paste mode, soft reset, and the raw REPL protocol |
| `micropython-esp32/src/serial_input.rs` | UART0 receive interrupt: fills a 2 KB ring buffer and sets the global `ABORT` flag on Ctrl-C |
| `micropython-esp32/src/storage.rs` | Finds the `vfs` partition, implements the file system's `Flash` trait with `esp-storage`, and moves an old `nvs` `main.py` into the file system |
| `micropython-esp32/partitions.csv` | Partition table: `nvs`, `phy_init`, 3 MB `factory` app, 960 KB `vfs` for files |
| `micropython-esp32/tools/mpy.py` | Host tool: run, save, show and erase scripts over USB serial |
| `micropython-esp32/scripts/` | The demo and example scripts |
| `micropython-esp32/build.rs` | Picks the script (`MPY_SCRIPT`, or the board's demo) and hands its path to `include_str!` |
| `micropython-esp32/Cargo.toml` | Declares the `tft` feature. `mipidsi`, `embedded-graphics` and `embedded-hal-bus` are optional dependencies, so boards without a display don't pull them in |
| `micropython-esp32/Makefile` | Docker build and host flash/monitor (with `partitions.csv`), with the `FEATURES`, `SCRIPT`, `ERASE_FILES` and `PORT` variables |

#### How the hardware layer works

* **Pins by number at runtime.** `esp-hal` normally hands out one typed object per pin at startup. To let scripts pick
  pins, `Board` takes them with `AnyPin::steal(n)` (after checking the allowlist) and drives them with `Flex`, which can
  switch between input and output.
* **ADC.** The `esp-hal` ADC driver is typed per pin, so the three ADC pins are set up once at boot. They're the
  input-only GPIO34/36/39, so analog inputs can't collide with digital outputs.
* **PWM.** Each `pwm()` call configures an LEDC timer and channel and then drops the driver objects; the hardware keeps
  running. It tries duty resolutions from 14 bits down until one fits the requested frequency.
* **Watchdog.** `wdt_enable` sets the RTC watchdog's first stage to reset the whole system. `sleep_ms` waits in 100 ms
  chunks and feeds the watchdog in between, so only a script that stops sleeping (a busy loop, a hang) gets reset.
* **TTGO console.** `print()` and the drawing functions share one `TftConsole` through a `RefCell`: `print()` goes
  through `SharedConsole` (the `Output`), drawing through the bridge.
* **Ctrl-C.** A UART0 receive interrupt moves incoming bytes into a ring buffer and sets the global `ABORT` flag when it
  sees Ctrl-C. The interpreter checks that flag before every statement (`set_abort_flag`), and `sleep_ms` checks it
  every 100 ms, so any script can be stopped. Output still goes through `esp_println`, with `\n` sent as `\r\n`.
* **Raw REPL.** Ctrl-A switches to MicroPython's machine protocol: input isn't echoed, Ctrl-D runs it, and the reply is
  `OK`, the output, `\x04`, the error, `\x04`, `>`. Raw-paste mode is declined (`R\x00`), so tools fall back to plain
  raw mode. `tools/mpy.py` sends `#@save`, `#@cat` and `#@erase` through the same channel.

#### Generic ESP32 build (default)

* The onboard LED is on **GPIO2**, common on ESP32 DevKit boards. If yours is elsewhere, change `LED_PIN` in `src/bin/main.rs`,
  or just use `pin_write(n, 1)` in your script.
* `print()` output appears in the serial monitor (`make monitor`).

#### TTGO T-Display build (`--features tft`)

* The display driver is `mipidsi` (ST7789) on SPI2 at 40 MHz in SPI mode 0.
* The screen runs in landscape at **240 × 135 px** (rotated 90°, panel offset 52/40, inverted colors).
* Console text uses `FONT_6X10` in a 6 × 12 px cell with a 4 px margin: **38 columns × 10 rows**, light green on black
  by default (`color()` changes it). The text area covers y = 4 to 123, so y ≥ 124 is free for a status bar.
* `\n` starts a new line, `\r` returns to column 0, and long lines wrap. When the screen is full, the text **scrolls up
  half a screen**. Each line is rendered into a 5.6 KB RAM strip and sent in one SPI transfer. A full redraw takes about
  25 ms, so `help()` (about 40 lines) prints in about 1.4 s.
* Scrolling repaints only the text area. Drawings inside it are overwritten by later `print()` output; call `cls()` first
  for a full-screen drawing.
* All output is copied to the serial monitor as well.

| TFT signal | ESP32 GPIO |
|------------|------------|
| SCLK | GPIO18 |
| MOSI | GPIO19 |
| CS   | GPIO5  |
| DC   | GPIO16 |
| RST  | GPIO23 |
| Backlight | GPIO4 |

#### Adding your own board

1. Add a feature in `micropython-esp32/Cargo.toml`, for example `myboard = []`, plus any optional `dep:` crates it needs.
2. If the board needs its own output (LCD, OLED, ...), add a module that implements `micropython_rs::Output`, and gate it in `src/lib.rs` with `#[cfg(feature = "myboard")]`.
3. In `src/bin/main.rs`, add a `#[cfg(feature = "myboard")]` `main()` that creates a `Board` with your pin allowlist, and a
   `HardwareBridge` whose `call_args` handles your extra functions and passes the rest to `board.call(...)`.
   Build its tables with `board_functions!(HwFn::new(...), ...)` and `board_constants!(("NAME", value), ...)`.
4. Add a default demo in `scripts/` and pick it in `build.rs`, then build with `make flash FEATURES=myboard`.

### Toolchain setup (first time only)

1. Before prerequisites
```bash
echo 'export PATH="$HOME/.cargo/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc

export PATH="$HOME/.cargo/bin:$PATH"
espup install
```

2. Check versions
```bash
$ espflash --version
espflash 4.7.0

$ esp-generate --version
esp-generate 2.0.0
```

3. (Only needed for a brand-new project; this repo already includes it.) How the `micropython-esp32` project was generated
```bash
esp-generate --headless -o esp32 -o esp-backtrace micropython-esp32
```

4. If the Rust version on your OS and the Xtensa one don't match
```bash
mv ~/.rustup/toolchains/esp/bin/cargo ~/.rustup/toolchains/esp/bin/cargo.bak
ln -s "$(rustup which --toolchain stable cargo)" ~/.rustup/toolchains/esp/bin/cargo
```

5. If you still have Rust version problems, use the Docker build (this is what `make build` does)
```bash
docker pull espressif/idf-rust:esp32_latest

docker run --rm \
  -v "$(pwd)":/workspace \
  -w /workspace/micropython-esp32 \
  espressif/idf-rust:esp32_latest \
  bash -c "source /home/esp/export-esp.sh && cargo build --release"   # add: --features tft
```

### Example output

Generic ESP32 build (`make flash`). The interpreted Python output is at the end:
```bash
[2026-11-22T12:53:30Z INFO ] Serial port: '/dev/ttyACM0'
[2026-11-22T12:53:30Z INFO ] Connecting...
[2026-11-22T12:53:37Z INFO ] Using flash stub
Chip type:         esp32 (revision v1.1)
Crystal frequency: 40 MHz
Flash size:        16MB
Features:          WiFi, BT, Dual Core, 240MHz, VRef calibration in efuse, Coding Scheme None
MAC address:       xx:xx:xx:xx:xx:xx
App/part. size:    83,344/16,384,000 bytes, 0.51%
[00:00:02] [========================================]       2/2       0x10000  Verifying... OK!                                                                                       [2026-11-22T12:53:40Z INFO ] Flashing has completed!
Commands:
    CTRL+R    Reset chip
    CTRL+C    Exit

ets Jun  8 2016 00:22:57

rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)
configsip: 0, SPIWP:0xee
clk_drv:0x00,q_drv:0x00,d_drv:0x00,cs0_drv:0x00,hd_drv:0x00,wp_drv:0x00
mode:DIO, clock div:2
load:0x3fff0040,len:6072
load:0x40078000,len:15776
load:0x40080400,len:3920
entry 0x40080638
I (27) boot: ESP-IDF v6.1-829-g9a97f6c54ec 2nd stage bootloader
I (27) boot: chip revision: v1.1
I (27) boot.esp32: SPI Speed      : 40MHz
I (29) boot.esp32: SPI Mode       : DIO
I (32) boot.esp32: SPI Flash Size : 16MB
I (36) boot: Partition Table:
I (39) boot: ## Label            Usage          Type ST Offset   Length
I (45) boot:  0 nvs              WiFi data        01 02 00009000 00006000
I (51) boot:  1 phy_init         RF data          01 01 0000f000 00001000
I (58) boot:  2 factory          factory app      00 00 00010000 00300000
I (64) boot:  3 vfs              Unknown data     01 06 00310000 000f0000
I (65) esp_image: segment 0: paddr=00010020 vaddr=3f400020 size=02084h (  8324) map
I (75) esp_image: segment 1: paddr=000120ac vaddr=3ffb0000 size=004cch (  1228) load
I (80) esp_image: segment 2: paddr=00012580 vaddr=40080000 size=013b8h (  5048) load
I (89) esp_image: segment 3: paddr=00013940 vaddr=00000000 size=0c6d8h ( 50904) 
I (112) esp_image: segment 4: paddr=00020020 vaddr=400d0020 size=04540h ( 17728) map
I (120) boot: Loaded app from partition at offset 0x10000

Reset reason: Some(ChipPowerOn)
scripts/demo.py (built-in)
=== micropython-rs ===
Hello from ESP32
a = 21 b = 21
(a+b)*3-2**4//2 = 118
square 1 = 1 odd
square 2 = 4 even
square 3 = 9 odd
slept 200 ms
ADC34 raw: 1468
I2C devices: 0
Blinking onboard LED 3 times...
LED dimmed to 10% with PWM

micropython-rs 0.1.0 (e3f938c) REPL on ESP32
help() lists functions. Ctrl-C stops a script, Ctrl-D soft resets, Ctrl-E pastes.
>>>
```

TTGO T-Display build (`make flash FEATURES=tft`). The same text, the REPL included, is shown on the TFT screen:
```bash
...
I (131) boot: Loaded app from partition at offset 0x10000
Reset reason: Some(ChipPowerOn)
scripts/ttgo_demo.py (built-in)
=== micropython-rs ===
Board: TTGO T-Display
a = 21 b = 21
(a+b)*3-2**4//2 = 118
square 1 = 1 odd
square 2 = 4 even
square 3 = 9 odd
slept 200 ms
ADC34 raw: 1560
I2C devices: 0
buttons (1 = up): 1 1
battery ADC raw: 1565
TFT console active!

micropython-rs 0.1.0 (e3f938c) REPL on ESP32
help() lists functions. Ctrl-C stops a script, Ctrl-D soft resets, Ctrl-E pastes.
>>>
```


## Hardware regression tests

[`tests/hardware/`](tests/hardware) tests every feature on every connected board: the ESP32 (TTGO T-Display), the
ESP32-S3 and ESP32-C3, the XIAO MG24, the nRF52840, the ESP8266 (NodeMCU V3) and the RP2040 (W5500-EVB-Pico). One command finds the boards by their USB IDs, asks each what
it is (`#@version`: chip, build features, float size, commit), optionally reflashes it with its own build options, runs
the tests and writes a report:

```bash
tests/hardware/run.sh                      # every connected board; report in tests/hardware/reports/<date>/
tests/hardware/run.sh --flash              # reflash each first (make flash with the board's own options)
tests/hardware/run.sh --slow --destructive # more typing; a watchdog reset
python3 tests/hardware/run.py --list       # just the boards found
python3 tests/hardware/run.py --port /dev/ttyACM1 --only pins,files,closures
make hwtest ARGS="--flash"                 # the same through make
# a nightly run from cron:  0 2 * * * cd /path/to/micropython-rs && tests/hardware/run.sh --flash
```

Exit code 0 when everything passed, 1 when something failed, 2 when no board answered; `report.md`, `report.json`
and `log.txt` in the report folder (`latest` links to the newest). Needs pyserial.

| Part | What it checks |
|---|---|
| host ([`host_tests.py`](tests/hardware/host_tests.py)) | The REPL as a person uses it, over the serial port: the banner, a line, a `...` block, the up arrow, backspace, Ctrl-C (a line, an endless loop), paste mode, a traceback, Ctrl-D (13 checks); 10 lines of 120 characters typed at 4 ms per key; `machine.reset()` and the board coming back with `SOFT_RESET`; with `--destructive` a watchdog reset (`WDT_RESET`) |
| conformance | [`tests/cpython/*.py`](tests/cpython) run on the board: its output must be CPython's (the `.out` files), where the build has what a script needs (64-bit floats, a file system) |
| board ([`board/t_*.py`](tests/hardware/board)) | Run on the board after a small harness: `time` (sleeps, ticks, RTC, gmtime/mktime), `machine` (freq, IDs, reset cause, lscpu, a native benchmark), pins (output read back, pulls, refused pins), files, ADC, PWM (measured by the ADC on the MG24), I2C (a scan, an absent device), UART and SPI loopbacks on one pin (where the chip allows), timers and pin interrupts, memory (`MemoryError`, `RecursionError`, collection), and the board's own modules: `display`, `vga` (its timing measured on the pins), `mic`, `imu`, Wi-Fi, Ethernet (`lan`: link, DHCP, DNS, NTP, sockets, HTTP and HTTPS, `ssl`, `json` on the W5500-EVB-Pico) |

A feature the build doesn't have is a SKIP with the reason, not a FAIL. A board test prints one line per check,
`@@ PASS|FAIL|SKIP name :: detail`; a new test is a `t_<name>.py` with `check(name, condition, detail)` calls in
top-level `try:` blocks (flat: some builds allow only a few nested calls, see below), and `--only <name>` runs it alone.
Each script runs in a fresh session (a soft reset first, which skips `main.py`) and is stopped after 2 minutes.

Every board, 2026-11-28, each reflashed by `--flash` with this checkout's code:

| Board | Build | Passed | Failed | Skipped | Time |
|---|---|---|---|---|---|
| TTGO T-Display (ESP32) | `tft,vga` | 68 | 0 | 6 | 74 s |
| TTGO T-Display (ESP32), 2026-11-29, firmware 225fa42 | `tft,wifi` | 75 | 0 | 7 | 74 s |
| XIAO ESP32-S3 | `wifi,psram` | 67 | 0 | 7 | 54 s |
| ESP32-C3 Super Mini | `wifi` | 67 | 0 | 7 | 55 s |
| XIAO MG24 (Sense) | default | 72 | 0 | 5 | 55 s |
| nice!nano (nRF52840) | default | 50 | 0 | 18 | 51 s |
| NodeMCU V3 (ESP8266) | default | 65 | 0 | 9 | 64 s |
| W5500-EVB-Pico (RP2040) | default | 86 | 0 | 7 | 61 s |
| RP2040-Zero clone (RP2040) | `BOARD=zero` | 74 | 0 | 8 | 55 s |

The skips are what a build doesn't have: the loopbacks without a jumper (the MG24 routes TX and RX to one pin, the nRF52840 its UART's),
the other boards' modules (`display`, `vga`, `mic`, `imu`, Wi-Fi), 64-bit floats on the Arm boards, and on the
nRF52840 its ADC, PWM, I2C, SPI and timers (not written yet; files and the UART loopback since 2026-12-11: 61 passed, 15 skipped), on the ESP8266 the pull-down (GPIO0-15 have
none). With `--destructive`, the watchdog reset passed on the TTGO, the S3, the MG24 and the ESP8266 (the nRF52840 has
no watchdog yet: a SKIP). The ESP8266's and the RP2040's rows were measured later the same day, when those boards were
added; the RP2040's after a parser fix that counts checks with an empty detail, which the runs before dropped (their
counts are low by those passes: no failure was hidden, a failure always has a detail). What the suite found on its first runs:

* `vga.deinit()` left the pins routed to I2S: `Pin(25)` then read back 0 whatever was written. It now gives them back
  as plain GPIO.
* A board whose firmware is stuck (it doesn't read its console) blocked the run forever: a USB port then blocks
  every write. Writes now time out after 5 s, and the board is reported. Seen once on the ESP32-C3 after it was
  plugged in, on older firmware; a reset over USB-JTAG brought it back, a later plug-in didn't repeat it.
* On the ESP32-C3 Super Mini, GPIO2 (a strapping pin) is held high on the board: its pull-down reads 1. The tests
  use GPIO4, 5 and 10 there.
* On the ESP8266, a sleep that timer callbacks interrupted resumed with the time left before them: a 10 ms timer
  fired 69-90 times in `sleep_ms(500)` (40-65 expected). The sleep now ends at its original end.
* The TTGO build with VGA allows only 4 nested Python calls at the top level (74 KB of stack; a top-level statement
  takes about 43 KB, a call several KB, and creating an object counts twice: the class and `__init__`). Scripts that
  nest deeper get `RecursionError`; the tests are written flat for it.

## TODO list

- [x] Zero-copy Lexer (print, strings, integers, comments)
- [x] Stack-allocated AST Parser & Evaluator
- [x] #![no_std] ARM Cortex-M build verification
- [x] add assiggment in interpreted Python code "="
- [x] running external hello.py file with Python code by interpreter (instead of hardcoded version!)
- [x] running Python interpreted code on ESP32 real hardware by USB/UART monitor
- [x] blinking LED on ESP32 hardware from MicroPython interpreter written in RUST
- [x] Python `print()` on LilyGO TTGO T-Display TFT screen (`--features tft`)
- [x] board selection with Cargo features (generic ESP32 / TTGO T-Display)
- [x] Variables and basic arithmetic (+, -, *, /, //, %, ** with Python precedence and parentheses)
- [x] Control flow (if / elif / else, while, break / continue, with indentation tracking)
- [x] Comparisons, booleans, `and` / `or` / `not`, hex / binary literals, bitwise operators, augmented assignment
- [x] `def` functions with parameters, local variables, `return` and recursion
- [x] Hardware API on ESP32: time, GPIO, ADC, PWM, I²C, watchdog, reset cause, TFT drawing; `help()`
- [x] Scripts loaded from `.py` files at build time (`make flash SCRIPT=...`)
- [x] REPL over USB serial with Ctrl-C, paste mode and soft reset; MicroPython raw REPL (`mpremote run/exec`)
- [x] `main.py` saved in flash and uploaded over USB (`tools/mpy.py save`)
- [x] `import` of native modules written in Rust: `time` and a `display` drawing module (pixels, lines, shapes, text)
- [x] `global` statement, `abs`/`min`/`max`; `buttons` module and a two-button calculator app on the TTGO
- [x] Calibrated ADC readings (`adc_mv`, eFuse Vref), `battery_mv()`, and a voltmeter app with a live graph
- [x] Strings, bytes, containers, exceptions, classes, closures, files and `os`: Thonny 3.2.7–5.0 and mpremote work
- [x] Multi-byte I²C, UART and SPI with `bytes`; importing your own `.py` modules
- [ ] Compact Bytecode Compiler & Stack VM


## Contributing

Contributions are welcome! Whether you are fixing a typo, adding a new Python built-in, or improving docs for fellow Rust learners, feel free to open an issue or submit a pull request.

What CI runs, and how to run it yourself:

| Check | Command |
|-------|---------|
| Formatting, lints, tests, coverage ≥ 30 %, `no_std` builds | `cargo fmt --all -- --check`, `cargo clippy --all-targets -- -D warnings`, `make all` |
| Language features against CPython | `cargo test` runs `tests/cpython/*.py` and compares with the `.out` files (`make cpython-expected` writes them with CPython) |
| Thonny and mpremote end to end | see the `build-and-test` job in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) |
| Both ESP32 builds, memory report | `cd micropython-esp32 && make build [FEATURES=tft] && make report`: fails when the main stack drops below 128 KB or a function takes more than 32 KB of it ([`tools/fw_report.py`](micropython-esp32/tools/fw_report.py)) |
| Fuzzing (5 minutes in CI) | `cargo +nightly fuzz run eval fuzz/corpus/eval -- -dict=fuzz/fuzz.dict -max_total_time=300`: random scripts through the whole interpreter ([`fuzz/fuzz_targets/eval.rs`](fuzz/fuzz_targets/eval.rs)); seed the corpus with `tests/cpython/*.py` first |


## License

Licensed under either of Apache License, Version 2.0

