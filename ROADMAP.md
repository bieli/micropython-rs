# micropython-rs Roadmap

What comes next for micropython-rs, ordered by what embedded engineers need first.
Status: ✅ done · 🚧 in progress · ⬜ planned · ➡️ moved

## Phase 1: Code upgrades (foundation)

| # | Item | Why it matters | Done when | Status |
|---|------|----------------|-----------|--------|
| 1.1 | **Calls inside expressions**: `x = adc_read(34) * 3`, `print(millis())` | `HardwareBridge::call` already returns `Option<i64>`, but the result was dropped. Every sensor feature needs this | Calls are an RPN item, and a `None` result used in math is a `TypeError` | ✅ |
| 1.2 | **Error line numbers**: `Error at line 7: ZeroDivision` | On a device there's no debugger, so a bare `Err(ZeroDivision)` is hard to trace | The lexer tracks lines, and `Interpreter::error_line()` reports where the last error happened | ✅ |
| 1.3 | **Fuzzing the parser and interpreter** (`cargo-fuzz`) | Scripts are untrusted input, and a panic means the firmware resets | A fuzz target runs in CI for N minutes without panics or stack overflows | ✅ `fuzz/fuzz_targets/eval.rs`, 5 minutes in CI |
| 1.4 | **Execution step limit and abort flag** | Once loops exist, `while 1:` freezes the chip with no way out | `set_step_limit(n)` plus an `AtomicBool` abort flag (e.g. set by a UART Ctrl-C handler) | ✅ |
| 1.5 | **CI for firmware**: build both ESP32 variants in the `espressif/idf-rust` container and track binary size | Firmware breakage is currently caught only by hand | The CI job fails on build errors and reports `.text` size | ✅ both builds; `tools/fw_report.py` also checks the stack |
| 1.6 | **`#![forbid(unsafe_code)]` and stack budget docs** | Embedded users need to know the RAM cost up front | The README lists worst-case stack per `eval()`, measured on the ESP32 | ✅ |

Robustness work on 1.3, 1.5 and 1.6 (done after Phase 6):

* **1.3 Fuzzing:** `cargo +nightly fuzz run eval` sends random scripts through the lexer, parser, evaluator, heap and
  garbage collector, files and `import`, as several `eval()` calls on one interpreter (like a REPL session), with a
  small heap so out-of-memory paths run often and no stack floor so unbounded recursion would crash. Seeded with the
  conformance and example scripts and a dictionary of Python keywords. 4.1 million inputs (24 minutes, 10 workers)
  found nothing: no panic, overflow, hang or stack overflow. CI fuzzes for 5 minutes on every push.
* **1.5 Firmware CI:** both ESP32 builds in Espressif's container (as `make build`), then `tools/fw_report.py`: flash,
  IRAM, DRAM and `dram2` use, the main stack, and the biggest stack frames, decoded from each function's Xtensa
  `entry` instruction (and the `l32r`/`movsp` sequence of frames over 32 KB). It fails when the main stack drops
  below 128 KB or one function takes more than 32 KB of it: the Phase 5 stack bugs (an 80 KB frame, 64 KB of the
  stack lost to buffers) would have failed it. Checked by running the job's commands on a clean copy of the repository.
* **1.6 Stack budget:** measured on the TTGO with stack painting (`stack_peak()`, `scripts/stack_budget.py`), now in
  the README: 35 KB for a statement at the top level, 7.8 KB per call, 1.6 KB per nested block, 147 KB in the worst
  case found, of a 181 KB stack. Found while measuring: the REPL kept a second, temporary copy of the 15 KB
  interpreter in its stack frame (moves of the `with_` builders); built out of line now, which gave every script
  17 KB more stack. The core library is `#![forbid(unsafe_code)]` (the `iram` build only allows its `link_section`).

## Phase 2: Language features embedded engineers need most

| # | Feature | Why | Status |
|---|---------|-----|--------|
| 2.1 | **`if`/`elif`/`else`, `while`, `break`/`continue`**, with indentation | Without loops, no real firmware logic is possible. This is the biggest single unlock | ✅ |
| 2.2 | **Comparisons and booleans**: `== != < <= > >=`, `and or not`, `True`/`False` | Needed by 2.1 | ✅ |
| 2.3 | **Hex and binary literals and bitwise operators**: `0x40`, `0b1010`, `& \| ^ ~ << >>` | Daily work with registers, flags and masks | ✅ |
| 2.4 | **Augmented assignment**: `+= -= \|= &= <<=` | Common in counters and bit manipulation | ✅ |
| 2.5 | **`def` functions** (no closures) | Reusable code such as `blink(n)`. Needs a fixed-size call frame stack | ✅ |
| 2.6 | **`bytes`/`bytearray` from a static buffer pool** | Needed for I²C, SPI and UART payloads, while staying zero-heap. Moved to Phase 3: it depends on the bus API design (`HardwareBridge` passed only integers then) | ✅ `bytes` on the heap (5.2), through the bridge in 6.1; `bytearray` in 8.12 |

Phase 2 follow-ups found while building it:

* ✅ `for` loops with `range()`, the most common loop form in MicroPython code (5.3).
* ✅ `global` statement, so functions can update global counters and state (done, with `abs`/`min`/`max`).
* ✅ `hex()`/`bin()`/`oct()` output for register values (6.1).

## Phase 3: Hardware API (MicroPython-style names)

Start with flat functions that follow MicroPython's names. Move to `machine.Pin(...)`-style objects once attribute access exists.

| # | API | Notes | Status |
|---|-----|-------|--------|
| 3.1 | `sleep_ms(ms)`, `sleep_us(us)`, `ticks_ms()`, `ticks_diff(a, b)` | Same names as MicroPython's `time` module. Keep `delay_ms` as an alias | ✅ |
| 3.2 | `pin_mode(pin, OUT/IN/IN_PULLUP)`, `pin_write(pin, v)`, `pin_read(pin)` | Runtime pin numbers with an allowlist per board, so scripts can't touch the flash or PSRAM pins | ✅ |
| 3.3 | `adc_read(pin)`, `pwm(pin, freq, duty)` | Sensors, LED dimming and servos | ✅ |
| 3.4 | `i2c_write(addr, data)`, `i2c_read(addr, n)`, `i2c_scan()` | `i2c_scan()` is the first thing everyone runs with a new sensor | ✅ (6.2) |
| 3.5 | `uart_write`/`uart_read` and SPI transfers | GPS modules, modems, displays | ✅ (6.2) |
| 3.6 | Watchdog: `wdt_feed()`, plus automatic feeding inside `sleep_ms` | Production firmware has to recover from a hung script | ✅ |
| 3.7 | TFT functions: `cls()`, `color(r, g, b)`, `text(x, y, s)`, `backlight(on)`, and scrolling | Makes the `tft` feature useful beyond showing logs | ✅ |
| 3.8 | **Native modules with `import`**: `import display`, `from time import sleep_ms`; a `display` drawing module (pixels, lines, rectangles, circles, triangles, text) and a `time` module | Rust code grouped into MicroPython-style modules instead of one flat namespace | ✅ |
| 3.9 | **`buttons` module and apps**: debounced short/long presses, `display.number()` and fonts, and a two-button calculator (`scripts/calculator.py`) | Real interactive apps on the board without a PC | ✅ |
| 3.10 | **Calibrated ADC** (`adc_mv`, eFuse Vref), `battery_mv()`, and a voltmeter app (`scripts/voltmeter.py`) | Readings in millivolts instead of raw counts. ESP-IDF's 11 dB lookup table is still missing | ✅ |

Design note (✅ done): `HardwareBridge` now has a function table (`functions() -> &[HwFn]`) with argument counts,
used for checks and `help()`, plus `constants()` and string arguments (`call_args`). Dispatch is still a `match` on the name,
which keeps the trait simple.

Phase 3 status:

* 3.4 and 3.5 are done in Phase 6, with `bytes`: multi-byte I²C, UART1 and SPI3.
* PWM output and the I²C transfers were checked for errors on a TTGO T-Display, but not measured with a scope or a
  real sensor. UART and SPI were checked with loopback wires (`scripts/bus_loopback.py`), not with real devices.

## Phase 4: Developer experience on the device

| # | Feature | Why | Status |
|---|---------|-----|--------|
| 4.1 | **REPL over USB/UART** with line editing and Ctrl-C | The defining MicroPython experience: try code without reflashing | ✅ |
| 4.2 | **Script from flash**: `include_str!` at build time (`make flash SCRIPT=blink.py`), then a data partition with `main.py` | Users change Python code without touching Rust. Done: build-time embedding, and `main.py` saved in the `nvs` partition over USB (`tools/mpy.py save`) | ✅ |
| 4.3 | **Upload a script over serial** (MicroPython's raw REPL: works with `mpremote run/exec` and `tools/mpy.py`) | Fast edit, run, edit cycle | ✅ |
| 4.4 | **Example gallery** in `micropython-esp32/scripts/`: blink, button, ADC, I²C scan, TFT clock | Each one also doubles as a hardware smoke test | ✅ |
| 4.5 | **More boards**: ESP32-C3 and C6 (RISC-V), and an SSD1306 OLED feature | Cheap boards that many people already own | 🚧 the C3 (7.12, ✅) and the C6 (7.29, built, not yet on a board); the OLED: MicroPython's `ssd1306` driver (`micropython-esp32/modules/ssd1306.py`, frozen into the ESP32, RP2040 and PC builds; I2C and SPI), drawing with `framebuf` (8.17, in Rust: 16 characters 0.9 ms instead of 100), checked against CPython and a pixel model (`tests/machine_module.rs`) and run on a TTGO with a model of the bus (the same buffers as CPython; `show()` 5 ms); not yet with a display |

Phase 4 follow-ups found while building it:

* ✅ `str()`, string concatenation and formatting (5.1, 5.5).
* ✅ Importing `.py` files as modules (6.3), and a `machine` module with `Pin` objects (7.1).
* ✅ A file system: a flat file system in a `vfs` partition (`src/flatfs.rs`, `tools/mpy.py ls/put/get/rm`), with
  `open()` / `os` for scripts (5.6), so `mpremote cp`/`ls` and Thonny's file browser work.
* Raw-paste mode for faster uploads (plain raw mode works).

## Phase 5: Python features for Thonny (and for scripts)

Thonny reads and saves device files by running Python helper code on the board (see README, "Files on the board").

| # | Feature | Needed by | Status |
|---|---------|-----------|--------|
| 5.1 | **Real strings** on a fixed-size heap with a garbage collector: escapes, `+`/`*`, `len`, indexing/slicing, `in`, `str()`/`repr()`, `int()`/`ord()`/`chr()`, string methods | Thonny 3.2.7+ | ✅ |
| 5.2 | **`bytes`**: `b'...'` literals, `binascii.hexlify`/`unhexlify`, `encode()`/`decode()`, `hex()` | Thonny 3.2.7+ (file transfer) | ✅ |
| 5.3 | **Containers**: list, tuple, dict, `for` with `range()`, list/dict comprehensions, `split`/`join`, `del`, `is`, `x if c else y` | Thonny 3.2.7+ | ✅ |
| 5.4 | **Exceptions**: `try`/`except`/`else`/`finally`, `OSError`/`ImportError`, `except X as e`, `raise`, `assert`, Python tracebacks | Thonny 3.2.7+ | ✅ |
| 5.5 | **Built-ins**: keyword arguments (`print(..., sep=, end=)`), default parameters, `lambda`, functions as values, `hasattr`/`getattr`, `globals()`, `id`, `isinstance`/`type`, `dir`, `builtins`, `%`/`format()`/f-strings | Thonny 3.2.7+ | ✅ |
| 5.6 | **`os` and `open()`** on the flash file system: file objects (read/readline/write/with/iteration), `os.listdir/remove/rename/stat/size/statvfs/uname` | Thonny 3.2.7+, `mpremote cp/ls` | ✅ |
| 5.7 | **Thonny 3.2.7 end to end**: connect, file list, open `main.py`, save, Run/Stop (`tools/thonny_e2e.py` with Thonny's own backend code; also `mpremote fs`; bound methods, `os.ilistdir`) | milestone | ✅ on the PC (`mpy-cli --repl`); on the board: run `tools/thonny_e2e.py --port` |
| 5.8 | **Classes** (inheritance, `super()`, `@classmethod`/`@staticmethod`, `__str__`/`__enter__`, own exceptions), closures and decorators, `*args`/`**kwargs`, `sys`, `os.getcwd` | Thonny 4.x/5.x | ✅ (`tools/thonny5_e2e.py`: Thonny 4.1.7 and 5.0.0) |

**Phase 5 is done**, on the PC and on a TTGO T-Display:

* Thonny 3.2.7, 4.1.7 and 5.0.0 and mpremote work: `tools/thonny_e2e.py` and `tools/thonny5_e2e.py` pass against
  `mpy-cli --repl` (in CI) and against the board (`--port /dev/ttyACM0`).
* Every language feature is checked against CPython: `tests/cpython/*.py` must print what CPython printed, run by
  `cargo test` and, with `tools/mpy.py run`, on the board (all identical).
* Found on the board: the stack. The REPL's buffers were built on the stack before being copied to their statics
  (64 KB of the 118 KB stack, now `ConstStaticCell`), the old-`main.py` migration buffer stayed in `main`'s frame
  (24 KB, now out of line), and deep recursion overflowed it. The interpreter now has a stack guard
  (`set_stack_floor`): too deep raises `RecursionError` instead of crashing the board.

Left for later (documented in the README): `frozenset` (sets: 8.11), generators, `nonlocal`, operator methods (`__add__`,
`__eq__`, ...), multiple inheritance (8.21), step slices (`a[::2]`). (`bytearray`: 8.12.) (Importing `.py` files: done in 6.3.)

Found while building 5.1:

* **Speed on the ESP32:** with the heap and the shared value stack, tight loops got ~20% slower on the ESP32
  (5000 empty `while` passes: 829 ms before, 1005 ms after) although the host was unchanged, and after 5.8 they
  took 1635 ms: the flash instruction cache. Fixed with the `iram` feature of the core library (the hot loop runs
  from IRAM): 897 ms, with all of Phase 5 in; drawing 50 pixels takes 31 ms (34 ms before Phase 5).

**Later:** once loops and functions exist and profiling shows the evaluator is a bottleneck, add the
bytecode compiler and VM, plus a `const` folding pass.

## Phase 6: Buses and modules (unblocked by Phase 5)

Phase 5's heap made `bytes` possible, which the bus APIs of Phase 3 were waiting for, and its file system made
`import` of `.py` files possible.

| # | Feature | Why | Status |
|---|---------|-----|--------|
| 6.1 | **Bytes through `HardwareBridge`**: `Arg::Bytes` arguments, functions that return bytes (`HwFn::returning_bytes`, `call_bytes`/`call_module_bytes`, up to `MAX_BRIDGE_BYTES` = 512), `bytes([1, 2])` / `bytes(iterable)`, `hex()`/`bin()`/`oct()` | Bus payloads in both directions, without allocations in the bridge (it writes into a heap buffer it's given) | ✅ |
| 6.2 | **Firmware buses**: `i2c_scan()` (addresses as bytes), `i2c_write`, `i2c_read`, `i2c_write_read`; `uart_init/write/read/any` on UART1; `spi_init/write/transfer/read` on SPI3, on any allowed pins | 3.4 and 3.5: sensors, GPS modules, modems, displays | ✅ on a TTGO T-Display (loopback) |
| 6.3 | **`import` of your own `.py` modules** from the file system: own globals per module, cached (`sys.modules`-like), `from m import f`, `m.x = v`, errors don't leave half-imported modules; source read into a fixed module memory (`with_module_memory`, 16 KB on the ESP32) | Splitting a project into files, libraries for sensors | ✅ |
| 6.4 | Docs, `tests/cpython/modules.py`, board checks | | ✅ |

**Phase 6 is done**, on the PC and on a TTGO T-Display:

* UART: a TX-to-RX wire on GPIO25 returns what was sent at 115 200 and 9 600 baud; `uart_any()` counts what's
  waiting, an empty read returns `b''` after the timeout. SPI: a MOSI-to-MISO wire on GPIO27 returns every byte,
  also in a 512-byte transfer. I²C: without devices, `i2c_scan()` is `b''` and `i2c_read` raises `OSError`.
  The flash pins (6–11) are refused. All in `micropython-esp32/scripts/bus_loopback.py`.
* `tests/cpython/modules.py` (modules written to files, then imported) prints what CPython prints, on the PC and
  on the board, like the ten other conformance scripts. Thonny 3.2.7 and 5.0 still pass against the board.
* Found on the board: the REPL's 64 KB of buffers (plus the new 16 KB module memory) came out of the main stack,
  because statics and the stack share the main data RAM. They moved to the ESP32's second data RAM region
  (`dram2`, 96 KB the bootloader leaves free), so the stack got 80 KB back. `MAX_VARS` went from 64 to 128 (deep
  method chains with `**kwargs` ran out of variable slots), and `MAX_NESTING` from 24 to 40, raising
  `RecursionError` like the stack guard instead of `MemoryError`.

Open after Phase 6 (the `machine` module is done in 7.1): (`bytearray`, in-place buffers: 8.12) packages (`import a.b`), and testing against real sensors (an MPU6050 on I²C, a GPS on UART).

## Phase 7: MicroPython compatibility (developer experience)

| # | Feature | Why | Status |
|---|---------|-----|--------|
| 7.1 | **`machine` module**: `Pin`, `ADC`, `PWM`, `I2C`/`SoftI2C`, `UART`, `SPI`/`SoftSPI`, `WDT`, `reset`, `freq`, `unique_id`, written in Python (`micropython-esp32/modules/machine.py`) and built in as a frozen module (`Interpreter::with_frozen_modules`) | Code from MicroPython tutorials runs unchanged | ✅ on a TTGO T-Display (`scripts/machine_demo.py`) |
| 7.2 | Raw-paste mode | Faster uploads from Thonny and mpremote | ⬜ |
| 7.2a | **CPU clock at build time**: `make flash CPU_MHZ=80/160/240` (80 by default); `machine.freq()` reports it | Scripts run 2× / 3× faster when power doesn't matter | ✅ measured on the TTGO (README, "CPU clock") |
| 7.4 | **Floats** (double precision) and the `math` module, `float()`, `round()`, `divmod()`, `pow()`, `%f %e %g` formatting, `time.sleep(0.5)` | Sensor maths in volts, degrees, percent; MicroPython tutorials use floats everywhere | ✅ identical to CPython (`tests/cpython/floats.py`) on the PC and on the TTGO |
| 7.5 | **Single precision floats** (`float32`, `make flash FLOAT=32`), like MicroPython's ESP32 port | Its digits and rounding; the FPU | ✅ measured on the TTGO (README, "Single precision") |
| 7.6 | **Wi-Fi: `network.WLAN`** (station mode) like MicroPython's ESP32 port: `active`, `scan`, `connect`, `isconnected`, `status`, `ifconfig`, `config`, `disconnect` (`FEATURES=wifi`) | Connected boards; the base for sockets and HTTP | ✅ on a TTGO with a WPA2 network |
| 7.7 | **`Pin.irq()` and `machine.Timer`**: soft interrupts like MicroPython's (callbacks between statements, during sleeps and at the prompt) | Buttons, periodic tasks, event-driven code from MicroPython tutorials | ✅ on a TTGO (edges on a looped-back pin, timers) |
| 7.8 | **Wi-Fi access point**: `network.WLAN(network.AP_IF)` with `config(ssid=, key=, authmode=, channel=, hidden=, max_clients=)`, `ifconfig()`, `status('stations')`, alone or with the station; a DHCP server in the firmware | The board's own network for setup pages and phones | ✅ on a TTGO, joined from a Linux laptop |
| 7.9 | **The clock**: `time.time()`, `gmtime()`, `localtime()`, `mktime()`, `time_ns()`, `ticks_add()` (MicroPython's ESP32 epoch, 2000), `machine.RTC`, `ntptime` over Wi-Fi (DNS and SNTP in the firmware), `gc`, `display.backlight()`; the yard lights app (`scripts/yard_lights.py`) | Schedules by the time of day: lights, irrigation, logging with timestamps | ✅ on a TTGO with NTP over Wi-Fi |
| 7.10 | **Clearer errors**: tracebacks name the module file and line (`File "sensors.py", line 5`) under the script's line; `SyntaxError: expression too complex` instead of `MemoryError` for statements too big to parse; `except MemoryError` works with a full heap | Errors in `machine`/`network` code and big expressions pointed at the wrong place or the wrong cause | ✅ host tests |
| 7.11 | **ESP32-S3** (`make flash CHIP=esp32s3`, e.g. Seeed XIAO ESP32-S3): chip features for esp-hal and the drivers, the console on the chip's USB-Serial/JTAG, the S3's pins, calibrated ADC, Wi-Fi with a 141 KB stack | More RAM and a native USB port; XIAO-sized boards | ✅ on a Seeed XIAO ESP32-S3 (REPL, mpy.py, pins, timers, Wi-Fi, NTP, access point) |
| 7.12 | **ESP32-C3** (RISC-V; `make flash CHIP=esp32c3`, e.g. ESP32-C3 Super Mini): the riscv32imc target with rust-lld, `portable-atomic` for the core without atomics, the C3's pins, SPI2, reset reasons, the scheduler's software interrupt for Wi-Fi; `make report` reads RISC-V frames | Cheap, tiny RISC-V boards | ✅ on an ESP32-C3 Super Mini (REPL, mpy.py, pins, IRQs, timers, Wi-Fi, NTP, access point) |
| 7.13 | **`machine.lscpu()` and `machine.bench()`**: the board's chip, CPU, memory and build like Linux's lscpu; native speed tests (i32/i64, f32/f64, clz, RAM, flash, GPIO) and Python ones | Compare boards and builds; see where the time goes | ✅ on all three boards (README, "The `machine` module") |
| 7.14 | **Statement cache** (`Interpreter::with_stmt_cache`): loop and function bodies are lexed and parsed once, not on every pass | The lexer and parser took over half of a loop's time | ✅ 2.1-2.2x faster arithmetic in loops on the ESP32 (README, "Statement cache") |
| 7.15 | **Function table outside the interpreter** (`Interpreter::with_func_slots`, up to 255 slots; 16 built in): the struct is 15 KB instead of 30 on the ESP32, starting the REPL needs 40 KB of stack instead of 88, the S3 gets 128 slots | Fixed 96 functions; three copies of the struct on the stack at boot | ✅ on the TTGO; positional calls skip `CallArgs`: 5.5 KB of stack per Python call instead of 7.5 |
| 7.16 | **Heap object table of any size** (`Interpreter::with_heap_table`, up to 65 535) and a collector for big heaps (bounded work list with deferral, only the used part of the table, radix-sort compaction); **PSRAM heap** (`FEATURES=psram`) | 512 objects and 32 KB were the limit for buffers, JSON and MQTT payloads | ✅ on a XIAO ESP32-S3: 7.25 MB heap, 65 535 objects |
| 7.17 | **Rich return values from Rust** (`HwFn::returning_values`, `HardwareBridge::call_values`, `Returns`): floats, strings, bytes, tuples, lists and dicts | Rust code could only return an int or up to 512 bytes, which Python then decoded (Wi-Fi scans cut at about 12 networks, `time.gmtime` in Python) | ✅ on all three boards (80 MHz, Wi-Fi on). ESP32-S3: `time.gmtime()` 28.6 → 0.32 ms (89×; `micropython_rs::calendar`), `mktime()` 18.3 → 1.0 ms, `ifconfig()` 4.1 → 1.0 ms, `RTC.datetime()` 6.9 → 2.8 ms, `lscpu()` 46 → 7 ms. TTGO (ESP32): `gmtime()` 43 → 0.69 ms and 2 → 4 calls deep, `mktime()` 22.8 → 1.3 ms, `ifconfig()` 7.9 → 2.0 ms, `RTC.datetime()` 10.1 → 4.2 ms, `lscpu()` 79 → 12 ms. ESP32-C3: `gmtime()` 0.48 ms, 13 networks in one scan (more than the old 512 bytes held); its 250-object heap found a missing collect before the call (fixed). A complete example: `examples/bme280.rs`, a BME280 module (tuple, dict, nested dict, list returns), checked against the datasheet |
| 7.18 | **A second chip family: the Seeed XIAO MG24** (EFR32MG24, Cortex-M33). The REPL moved into `micropython-port` (a `Port` trait; no chip code; tested on a mock board), the ESP32 firmware uses it unchanged; `micropython-mg24/` (stable Rust, probe-rs) | Boards beyond Espressif: Silicon Labs' Matter/Thread chips, with the same scripts and tools | 🚧 REPL, raw REPL, mpy.py, mpremote on the board (64 KB heap, 115 KB stack); `machine` and `time` with micropython-esp32's frozen modules (Pin, I2C on any pins, RTC, ticks/sleep, lscpu, bench) at 38 MHz; files in the internal flash (flatfs, 30 × 32 KB; mpy.py, mpremote fs, main.py at boot); Pin.irq, Timer, WDT, ADC, PWM, I2C on any port (the Sense's IMU answers), UART, SPI, the `imu` module (the Sense's LSM6DS3TR-C); 78 MHz (DPLL locked to the 39 MHz crystal; +7 ppm time); one job per pin; the `mic` module (any analog microphone; the Sense's MSM381 on PC9, timer-triggered ADC, WAV) |
| 7.19 | **A third chip family: nRF52840** (nice!nano v2 / SuperMini, Adafruit UF2 bootloader; `micropython-nrf52/`, stable Rust, no probe) | Nordic's Bluetooth/Thread chips on cheap Pro Micro boards, flashed over USB alone | 🚧 the REPL on the chip's own USB (CDC-ACM; 1200-baud touch for `make flash`), flight recorder in flash, `machine`/`time` (Pin, ticks/sleep, RTC, lscpu, bench) at 64 MHz; next: files, peripherals |
| 7.20 | **VGA output from resistors** (`FEATURES=vga`, ESP32): the `vga` module, 320x240 in 64 colours as 640x480 at 60 Hz, from I2S1 + DMA (a descriptor ring with the syncs in the pixel bytes); the TFT mirrored; `vga_screen_demo.py`; the drawing part shared (`micropython-port`, embedded-graphics) | A big screen from a few resistors, and a UI to show on it | 🚧 timing and pixels measured on the TTGO (pin probe), screenshots from the framebuffer; a monitor test (VGA-to-HDMI and a grabber) next; not with Wi-Fi on the ESP32 (RAM); the S3, nRF52840 and MG24 to come |
| 7.21 | **A fourth chip family: ESP8266** (NodeMCU V3, CH340; `micropython-esp8266/`): a Rust static library in an ESP8266_RTOS_SDK v3.4 app (esp-hal and espflash dropped the chip), built in Docker (the Rust ESP toolchain, LX106 GCC, the SDK), flashed with esptool.py | The cheapest and most common IoT board, with the same scripts and tools | 🚧 REPL, raw REPL, mpy.py; `machine` and `time` (Pin with D0-D8, Pin.irq, Timer, WDT, A0, PWM, I2C, SPI, UART1 TX, RTC, lscpu, bench) at 160 MHz; files in a 1 MB flash partition; the hardware suite 65/0/9. 96 KB of DRAM: a 52 KB stack (4 nested calls), the object heap in IRAM. Found on the way, for every board: a session starts with 24 KB less stack, a function takes 116 bytes instead of 200, `#@write` streams. Wi-Fi (`FEATURES=wifi`) works but is experimental: the radio needs 31 KB, which leaves top-level code only and no `machine`/`network`; next: cut the interpreter's stack use |
| 7.22 | **A fifth chip family: RP2040** (WIZnet W5500-EVB-Pico, `micropython-rp2040/`): stable Rust, rp2040-hal 0.12, no probe or SDK (BOOTSEL and picotool; the 1200-baud touch) | Raspberry Pi's chip and wired Ethernet, with the same scripts and tools | 🚧 REPL on the chip's USB; `machine`/`time` (pins, IRQs, ADC with the temperature sensor, PWM, I2C/SPI in software, UART0/1, Timer, WDT, RTC, lscpu, bench) at 125 MHz; files in the flash's second MB; the hot loop from RAM (function calls 2.7 -> 5.1 k/s); **Ethernet**: network.WIZNET5K, DHCP, DNS, NTP, `socket`/`usocket` (TCP clients and servers, UDP: 5 at once), urequests over the W5500's hardware TCP/IP; **HTTPS**: TLS 1.3 (embedded-tls, the certificate not verified), `ssl`/`ussl`, urequests `https://`, a frozen `json`; the hardware suite 86/0/7. The boot ROM's float multiply gets an infinity's sign wrong: not used. Next: certificate checks (a CA bundle in flash)? Less stack per Python call? |
| 7.23 | **WCH CH585, EXPERIMENTAL** (`micropython-ch585/`, no board): QingKe V3C RISC-V, 128 KB SRAM, from the datasheet and WCH's SDK; its own startup (no runtime crate) | WCH's chips, with the same scripts | 🧪 builds, links, runs in an emulator (`tools/emulate.py`: 14 REPL checks, UART1 and SysTick interrupts, Ctrl-C; in CI); UART1 console, pins, time, reset, lscpu, bench. Not yet: files (WCH's closed ROM library), ADC, PWM, I2C, SPI, USB, BLE. The CH570D (12 KB of SRAM) can't hold the interpreter: see the README |
| 7.24 | **Seeed XIAO STM32C5, EXPERIMENTAL** (`micropython-stm32c5/`, no board): STM32C5A3CG, Cortex-M33, from ST's device pack, HAL and Zephyr's board; no PAC (registers from ST's header) | ST's newest mainstream chip, and CAN | 🧪 builds, links, runs in an emulator with a model of FDCAN (`tools/emulate.py`: 24 checks, in CI); USART1 console (D6/D7), pins, LED, time, reset, UID, lscpu, bench; **CAN**: both FDCAN controllers (classic and FD, bit rate switching, loopback and silent modes, the on-board transceiver's standby), MicroPython's `pyb.CAN` API in a frozen `can` module. Not yet: USB CDC, filters, 144 MHz, ADC, I2C (the IMU), SPI, files |
| 7.25 | **Seeed XIAO RP2350, EXPERIMENTAL** (`micropython-rp2350/`, no board): rp235x-hal 0.4 and its PAC, from the RP2040 port | Raspberry Pi's newer chip (Cortex-M33, 520 KB) | 🧪 builds, links; the UART-console build runs in an emulator (`tools/emulate.py`: 14 checks, in CI); USB CDC console with the 1200-baud touch, the IMAGE_DEF block, UF2 (RP2350 Arm secure), pins, LED, time, reset, BOOTSEL, lscpu, bench. Not yet: the second core, PIO, ADC, PWM, I2C, SPI, files |
| 7.26 | **Seeed XIAO nRF54LM20A, EXPERIMENTAL** (`micropython-nrf54lm20/`, no board): nrf-pac 0.4 (`nrf54lm20a-app`), Zephyr's board files | Nordic's newest (Cortex-M33, 511 KB, BLE 6) | 🧪 builds, links, runs in an emulator with a model of UARTE20's EasyDMA (`tools/emulate.py`: 15 checks, in CI); UARTE20 console through the SAMD11's USB (double-buffered DMA receive, Ctrl-C), TIMER20 time, pins, the RGB LED, reset, device ID, lscpu, bench. Not yet: radio, USB HS, ADC, PWM, I2C, SPI, files |
| 7.27 | **WeAct Black Pill, STM32F411CEU6** (`micropython-stm32f411/`): stm32f4xx-hal 0.23; no board yet | ST's popular F4 board, flashed over its ROM's DFU | 🚧 builds, runs in an emulator (`tools/emulate.py`: 17 checks, in CI); USB CDC console with the 1200-baud touch into DFU, `make backup` / `make flash` (dfu-util), pins, LED, time, reset, UID, lscpu, bench. Next: the first run on the board, files (sector 7), ADC, PWM, I2C, SPI, UART, the hardware suite |
| 7.28 | **Waveshare RP2040-Zero** (`micropython-rp2040/`, `BOARD=zero`; a Chinese clone): the RP2040 port without Ethernet | A tiny RP2040 board | ✅ on the board: USB REPL, all GPIOs, the WS2812 RGB LED on GP16 through PIO (`neopixel`, `led_on`/`led_off`), the hardware suite 74/0/8 |
| 7.29 | **ESP32-C6, EXPERIMENTAL** (`make flash CHIP=esp32c6`, pins as on the Seeed XIAO ESP32-C6; the board is on its way): the riscv32imac target, the C6's pins, ADC1 on GPIO0-2, I2C on 22/23, SPI2, the C3's reset reasons, the Wi-Fi scheduler's software interrupt; `make report` knows its single SRAM | Wi-Fi 6, BLE 5 and 802.15.4 (Thread, Zigbee) on a cheap RISC-V chip | 🧪 builds at every level, with Wi-Fi, `FLOAT=32`, `CPU_MHZ=160` (CI: `c6-full`, `c6-wifi`); 279 KB of stack (191 KB with Wi-Fi); espflash makes the image. Next, on the board: the USB console, mpy.py, pins, IRQs, ADC full scale, Wi-Fi, the hardware suite |
| 7.30 | **Locked firmware: the REPL only with `THONNY=1`** (ESP32 boards; `Port::LOCKED` in `micropython-port`, the `thonny` feature): without it the board runs its `main.py` (or `SCRIPT`) and nothing typed reaches the interpreter (no `>>>`, no raw REPL, Ctrl-C ignored); develop with `THONNY=1`, save, reflash locked (files kept), or build the program in (`SCRIPT=`, `ERASE_FILES=1`) | Devices whose programs nobody reads over USB | ✅ `micropython-port/tests/repl.rs`: a locked mock board runs its program, then Ctrl-C, the raw REPL, `#@get`, a typed `open().read()`, Ctrl-D, paste mode do nothing (the test fails with the lock off); both TTGO builds compile (locked: 110 KB smaller ELF); CI builds `tft,thonny` too. On a TTGO (COZY FOX, `tft,espnow`, VIBE RADAR as `main.py`): Ctrl-C, Ctrl-A, `#@get main.py`, `#@version`, a typed `print(open('main.py').read())`, Ctrl-D and paste mode got nothing back (no prompt, no line of the program), the radar ran on and slept at 30 s; `tools/mpy.py` refused, naming `THONNY=1`; reflashed with `THONNY=1`, `main.py` was still there. Not covered: `espflash read-flash` (flash encryption, eFuses) |
| 7.30 | **ESP-NOW, EXPERIMENTAL** (`FEATURES=espnow`, on top of `wifi`): MicroPython's `espnow` module (`ESPNow`: `active`, `add_peer`/`mod_peer`/`del_peer`/`get_peer(s)`, `send`, `recv`/`irecv`, `any`, `peers_table`, `stats`, `set_pmk`, `config(timeout_ms=, rate=)`) over esp-radio's `esp-now`; `WLAN(STA_IF).config(channel=)` for the boards' common channel, `config(protocol=)` with `MODE_LR` for long range | Board-to-board messages with no access point: sensors to a gateway, remotes | 🧪 builds for the ESP32, S3, C3 and C6; `tests/espnow_module.rs` against a mock radio; **runs between two TTGOs** (`scripts/vibe_radar.py`, the VIBE RADAR distance demo): found in 212 ms, every acknowledged unicast answered (6.6 ms on average), RSSI both ways (fixed: it came out positive); +23 KB of image, 0.2 KB of RAM. Next, on boards: encrypted peers, the channel with a connected station, the S3 (XIAO) against a TTGO. Not done: iteration (needs `__iter__` in the interpreter) and `recvinto` (`bytearray`: 8.12), dropped-message counts. `rate=` and long range (`MODE_LR`, rates 41/42) run on a TTGO (broadcast timings); the range with LR not measured yet |
| 7.31 | **Bluetooth LE scanning, EXPERIMENTAL** (`FEATURES=ble`, ESP32; `micropython-esp32/src/ble.rs`, `radio.rs`, `modules/bluetooth.py`): MicroPython's `bluetooth.BLE` for scanning: `active()`, `irq(handler)` with `_IRQ_SCAN_RESULT` (addr_type, addr, adv_type, rssi, adv_data) and `_IRQ_SCAN_DONE`, `gap_scan(duration_ms, interval_us, window_us, active)` (`None` stops), `config('mac')`. The controller's HCI from esp-radio; the firmware sends Reset, Set Event Mask, LE Set Scan Parameters / Enable and parses LE Advertising Reports (a queue of 32, duplicates filtered per scan). Reports reach the handler through the event loop (event 200, `machine._event`), held back by the new `machine.disable_irq()` / `enable_irq()`. Wi-Fi and BLE share the radio controller's start (`radio::start`). Not yet: advertising, connections, GATT, BLE with Wi-Fi in one build | Finding and identifying BLE devices (sensors, beacons, phones) from MicroPython scripts; a scanner app on the TTGO (`scripts/ble_scanner.py`) | 🚧 On FERAL KOI (TTGO, f8:b3:b7:a1:7f:8c, 240 MHz, `tft,ble THONNY=1`): 23 reports in a 3 s scan (scan responses too), the end at 3012 ms, nothing dropped; the scanner app 45 scans in 3.5 min, 12-15 devices (thermometers, a MetaWear, a Govee, Apple, Google). `tests/bluetooth_module.rs`: the frozen module against a mock radio (events, defaults, `disable_irq`). Found on the way: the controller takes the UART0 RX interrupt over (input and Ctrl-C lost; set up again after its start); its 64 KB of DRAM left 76 KB of stack and room for 3 nested calls (RecursionError in the app), so the driver's heap went from 32 to 22 KB (15.9 KB used): 86 KB, 6 calls. ESP-NOW, C3 Wi-Fi and plain TTGO builds still build. CI builds `tft,ble` |
| 7.32 | **BLE thermometers** (`micropython-esp32/scripts/ble_thermometers.py`, on 7.31's scanning): temperature, humidity, battery % and mV of the sensors around from their advertisements: ATC1441 and pvvx (0x181A), BTHome v2 (0xFCD2, unencrypted), Xiaomi MiBeacon (0xFE95, unencrypted objects 0x1004/0x1006/0x100A/0x100D), Govee (manufacturer 0xEC88); stock Xiaomi firmware shown as encrypted. 3 sensors a page, °C/°F, devices that aren't sensors forgotten after each scan | The cheap thermometers around a home on a screen, no pairing, no hub | ✅ On FERAL KOI: 4 scans with injected presses, then 33 scans in 3 min (ATC_E97699 21.7-21.8 °C, 44 %, 83 %, 2954 mV; four stock LYWSD03MMC as encrypted), 216 objects / 24.5 KB free after them. `tests/bluetooth_module.rs` runs the app's decoders in the interpreter: the captured ATC and stock Xiaomi advertisements, pvvx, BTHome, MiBeacon, Govee (a negative temperature too), the same values as CPython. Found on the way: no `bytes.fromhex` (the test uses `binascii.unhexlify`) |
| 7.3 | **Feature levels** (`minimal`, `medium`, `full`; `full` by default) for the core library and the firmware (`make flash LEVEL=...`) | Smaller builds and less RAM for small chips | ✅ (README, "Feature levels") |

Done for 7.1:

* New in the interpreter: frozen modules (a `machine.py` on the file system comes first, as in MicroPython),
  hardware functions as values (`f = pin_write`, `reset = reset`; the script's own functions shadow them),
  `__call__` (`led()`, `led(1)`), and `MAX_FUNCS` 64 (the module takes 43 slots; 6 KB more stack on the ESP32).
* New in the firmware: open-drain pins (`OUT_OD`, `OUT_OD_PULLUP`), `pwm_u16` (16-bit duty, for `duty_u16` and
  servo pulses in `duty_ns`), `i2c_init(sda, scl, freq)`, `unique_id()` (the MAC address), `cpu_freq()`.
* Tested on the PC against a mock board that logs every hardware call (`tests/machine_module.rs`), and on the TTGO:
  blinking, the BOOT button, ADC, PWM, I²C scan, UART `readline()` and SPI over loopback wires, the watchdog.
* Found while writing it: a parameter with a default followed by `*args` or `**kwargs` (`def f(a, b=1, **kw)`) was a
  syntax error (fixed, in `tests/cpython/functions.py` now), and `I2C(...)` hung the board: the old I2C driver was
  dropped after the new one was made, which reset the peripheral under it.
* Still missing: (`Pin.irq` and `Timer`: done in 7.7) `RTC`, `Signal`, (the `*_into` methods: 8.12) `time.sleep(0.5)`
  (floats: done in 7.4), keyword-only parameters (`def f(*, x)`), and unpacking into attributes (`self.a, self.b = a, b`). One
  bus per kind (I²C, UART, SPI). A method call takes 1.2 ms at 80 MHz (`pin_write` 0.27 ms); `CPU_MHZ=240` (7.2a)
  makes that 0.43 ms. Changing the clock while running (`machine.freq(f)`, by saving it and rebooting) is open.

Done for 7.3:

* Cargo features `minimal`, `medium`, `full` (default), made of the parts `classes`, `format`, `files`, `modules`
  and `stdlib`. A missing part is replaced by a stub with the same entry points (`src/off/`), so its code isn't in
  the binary and the rest of the interpreter has no `#[cfg]` at its call sites; the limits (functions, variables,
  call depth, nesting, value stack) shrink with the level. Using a missing feature raises `NotImplementedError`.
* ESP32, generic build: 258 / 278 / 304 KB app (356 / 380 KB for `medium` / `full` with floats, 7.4), 10.0 / 15.5 / 22.7 KB for the interpreter in RAM, 29 / 35 / 42 KB of
  stack under a top-level statement. Checked on the TTGO at each level (conformance scripts, stack, speed).
* CI: `make levels` (lints, tests and the ARM build of `minimal` and `medium`), and a `minimal` firmware build.
* Not measured yet: the size on a Cortex-M chip (only the ARM build is checked).

Done for 7.4:

* `Value::Float(f64)`, float literals in the lexer, and the float paths in `src/floats.rs` (a stub in `minimal`):
  Python's arithmetic (CPython's `float_divmod` for `//` and `%`), NaN-aware comparisons, `repr()` as the shortest
  round-trip text laid out like CPython, `float()`, `round()` (half to even, correctly rounded `round(x, n)`),
  formatting types `f e g %` for `%`, `str.format` and f-strings, and the `math` module over `libm`.
* Like MicroPython: ints are converted to floats in mixed operations; `sum()` adds plainly. Like CPython (and
  MicroPython's double builds): 17 significant digits.
* On the ESP32: `floats.py` and all other conformance scripts identical to CPython; 86 KB more flash, no more RAM;
  1000 float additions 209 ms (ints 171 ms); int-only benchmark 2 % slower. Fuzzed with float tokens.
* Not done: complex numbers, floats returned by hardware functions (`HardwareBridge::call` returns ints).

Done for 7.5: `micropython_rs::Float` is `f64`, or `f32` with the `float32` feature; libm's `f32` functions;
`repr()` with 7 significant digits like MicroPython. On the ESP32 the maths is 2-11× faster natively (FPU instead
of the ROM's soft-float), but Python code only 0-13 % (the interpreter's own overhead is 35-100 times a soft-float
operation); 6 KB less flash, no RAM change. All measurements (native and Python, both builds) are in the README,
"Single precision".

Done for 7.6:

* `esp-radio` 0.17 (Espressif's Wi-Fi driver) on `esp-rtos` 0.2, both started by the first `wlan.active(True)`;
  `smoltcp` for DHCP and IP, polled when scripts ask and while they sleep (no background task); a 64 KB heap for
  the driver (16 KB in `dram2`, 48 KB of the main RAM). `network` is a frozen module (`modules/network.py`) over
  the firmware's `wifi_*` functions; `tests/network_module.rs` checks it against a mock radio.
* On the TTGO: scan 0.5-1 s, connected with DHCP in 2.7-5.3 s, `STAT_WRONG_PASSWORD` / `STAT_NO_AP_FOUND`
  reported, pings answered, the connection kept over soft resets and Thonny sessions; everything else unchanged
  (Thonny, conformance, buses), 2 % slower while connected.
* Costs: +435 KB flash, +53 KB IRAM, 70 KB of the stack (111 KB left), so it's a feature (`FEATURES=wifi`), not
  in every build; CI builds it with a 96 KB stack minimum.
* Next: `socket` (TCP/UDP over the same smoltcp interface), then `urequests`; static addresses. (Access point mode:
  done in 7.8.)

Done for 7.8:

* One driver configuration for the station, the access point or both (`ModeConfig::ApSta`); a second smoltcp
  interface at 192.168.4.1/24 with a DHCP server in the firmware (DISCOVER/OFFER, REQUEST/ACK/NAK, RELEASE;
  192.168.4.2 and up, 2-hour leases); joined devices from the driver's events; `network.py` with `AP_IF`.
* The network is also polled while the REPL waits for input (raw REPL included), so the access point keeps serving
  after a script ended and under Thonny.
* Found under load (both interfaces, a device joined, pings, scans): the driver's default buffers took the 64 KB heap
  to its limit. Now 6 + 12 receive and 12 transmit buffers and a 72 KB heap: 55 KB at most; the stack is 102 KB.
* Tested from a Linux laptop: WPA2 and open networks found, address 192.168.4.2 by DHCP, 50/50 pings (2.8-27 ms),
  1400-byte pings, both interfaces answering at once; the laptop's wired default route untouched.

Done for 7.9:

* Firmware: a wall clock (an offset to the boot timer, set by `rtc_set`), the native `utime` with `time()`,
  `time_ns()` and `ticks_add()`, and a frozen `time.py` with `gmtime`/`localtime`/`mktime` in Python (checked against
  CPython on 30 000 dates); `machine.RTC`. A smoltcp DNS socket and an SNTP request (`wifi_ntp`) behind a frozen
  `ntptime`; `display.backlight()`, on again after a script.
* Core: a `gc` module (`collect`, `mem_free`, `mem_alloc`, `objects_free`). The heap's object table is 512 entries at
  the `full` level (256 before): `machine`, `network` and `ntptime` alone kept 240 objects alive, so a script
  importing them ran out with 23 KB of the heap still free. +3 KB of interpreter RAM (31.4 KB REPL frame).
* Found on the board: a failed DNS lookup freed its query slot, and cancelling it again panicked (the board hung).
* `scripts/yard_lights.py`: sunrise/sunset from NOAA's equations (within 24 s of astral), EU summer time (matched
  `Europe/Warsaw` hourly over 3 years), NTP every 6 hours with retries, a watchdog, a status screen with buttons.
  Tested on the TTGO by setting the clock around sunset, sunrise and a night break; the watchdog restarted
  `main.py` 62 s after Ctrl-C.
* Next: a battery-backed clock (DS3231 over I²C) as a fallback; time zones as a module (`TZ` strings).

Done for 7.7:

* Core: `HardwareBridge::poll_event` (events by number), `set_events`, `resume_sleep` and `soft_reset`, and
  `Error::Pending`: a sleep that sees an event stops early with the time left; the interpreter runs the handler and
  resumes the sleep (nothing kept in the firmware, so a handler may sleep too). The handler is one Python function
  (`_irq_handler(f)`), called between statements (in `tick`, with the abort and step checks) and by
  `Interpreter::run_pending_events`, which the REPL calls at the `>>>` prompt. Handlers don't nest; errors are
  printed, Ctrl-C stops the script.
* Firmware: a GPIO interrupt handler that records the pins (`events.rs`), software timers (ids 0-3 and -1), sleeps in
  1 ms steps while events may come, and a soft reset that stops them. `machine.py`: `Pin.irq()`, `Timer`, and the
  dispatcher from event numbers to callbacks.
* `MAX_FUNCS` 96 for the `full` level (`machine` now takes 48 slots): 6 KB more RAM for the interpreter (29 KB REPL
  frame). Building the interpreter out of line (`from_parts`) keeps its temporary copies off the scripts' stack.
* Measured on the TTGO: a 50 ms timer fires 20 times in `sleep_ms(1000)`, a 100 Hz one 50 times in a 500 ms busy
  loop, both-edge interrupts give 10 callbacks for 5 pulses (values right), timers keep going at the prompt and stop
  on a soft reset, also with Wi-Fi connected; 6 % slower with a timer set, unchanged otherwise.
* Not done: level triggers, hard interrupts (Python in the interrupt itself), `Signal`,
  `micropython.schedule()`. (`RTC`: done in 7.9.)

## Phase 8: The interpreter on PCs (desktop port, the light plan)

The core is `no_std` and has no chip code, so `mpy-cli` (scripts, and a REPL that Thonny and mpremote speak to)
already runs on a PC. This phase makes it a desktop interpreter, MicroPython's unix/windows port in spirit, without
touching the boards.

| # | Feature | Why | Status |
|---|---------|-----|--------|
| 8.1 | **Builds and CI on three OSes** (`.github/workflows/desktop.yml`): tests and `mpy-cli` on Linux, macOS and Windows, x86_64 and ARM64 (macOS x86_64 cross-built); each conformance script through the binary; binaries for every push, a GitHub release for a `v*` tag; LF line endings everywhere (`.gitattributes`), CRLF and CR scripts read as CPython reads them | Scripts on any laptop or Raspberry Pi | ✅ green on GitHub on all six (Linux, macOS and Windows runners, x86_64 and ARM64; macOS x86_64 built only); the conformance scripts also pass with stacks down to 256 KB (Windows gives 1 MB); the release job runs at the first `v*` tag |
| 8.2 | **`micropython-pc/`**: `mpy-cli` in its own crate (the core is a library only now), `time` (the boards' frozen `time.py` on the OS clock: the 1970 epoch, a float `time()`, the local time zone, interruptible sleeps), `input()` (`EOFError` in the core), `sys.argv`, `sys.platform` (`Interpreter::with_sys`), `sys.exit(code)` as the exit status (`Interpreter::exit_status`), Ctrl-C, no REPL without a script; no panic on a closed pipe (`mpy-cli x.py \| head`) | Ordinary desktop scripts | ✅ `micropython-pc/tests/cli.rs` (8 tests: arguments, stdin, statuses, the clock, Ctrl-C, a closed pipe, the REPL); Thonny 3.2.7 and 5.0's backends pass against it; Windows type-checks |
| 8.3 | **Real files**: a folder as the file system (`micropython-pc/src/dirfs.rs`: `--root DIR`, the current one by default; `--ram` for a board's in RAM), the boards' flat names (no subfolders; nothing outside the folder), writes as in CPython (each `write()` at once; an unclosed file is saved) | Scripts that read and write data files, and import their own modules | ✅ `tests/cli.rs` (10 tests); Thonny 3.2.7 and 5.0's backends and mpremote run on an empty temporary folder; folders and paths: the deep plan |
| 8.4 | **PC-sized limits**: a `host` level (deeper recursion, more variables, a larger heap), the interpreter in a thread with a large stack; `MemoryError` instead of a collection per allocation when the heap is full (a 70 000-item list takes 1.8 s, 100 000 over 10 s with `mpy-cli`'s 1 MB heap) | Programs bigger than a board's | ✅ the `host` level (1000 calls, 8192 variables and values in flight; core tests at it in `make levels` and on every OS), `micropython-pc/src/memory.rs` (64 MB heap, `--heap MB`, buffers reused by soft reboots, a 256 MB stack and its floor: `RecursionError`, never a crash), lists grow into the room left (70 000 items: 1.8 s → 0.01 s; a full heap is a `MemoryError` in 0.2 s); `tests/cli.rs` (12 tests). Found, not done: 65 535 objects, 255 functions (dicts: 8.5) |
| 8.5 | **A hash index for big dicts** (the core, every board too): dicts of 32 entries and more get an open-addressing index (a `bytes` object of u32s) when a key is set, for the 4 most recently indexed; keys hashed as `==` compares them (numbers through the float type: `1`, `1.0`, `True` alike; strings by content; tuples by items); a match checked with `==`; kept by a collection while its dict lives, freed before a `MemoryError` | Dicts of thousands of keys on a PC (and bigger dicts on boards) | ✅ 200 000 int keys 168 s → 0.10 s, 50 000 string keys 37 s → 0.15 s (an index 8-16 bytes an entry); `tests/cpython/dicts_big.py` as CPython, also on 42-128 KB heaps (42 KB: the least, with or without indexes); +3 KB of code on the ESP32, 48 bytes of RAM |
| 8.6 | **The TTGO's apps on a PC**: `display` and `buttons` (`micropython-pc/src/ttgo.rs`: the board's calls, fonts and shapes on a frame buffer; presses with their times, so a click between two looks is a short press and a press let go late a long one) in an egui window (`window.rs`, the `gui` feature: the program's first thread waits for a script's first call, the interpreter's thread wakes it after drawing; keys and clicks; the picture stays after the script ends), `network`'s scan with the PC's Wi-Fi card (`wifi.rs`: `nmcli`, `netsh`, `system_profiler`) | `wifi_scanner.py` (and `calculator.py`, `display_demo.py`) on a laptop, unchanged | ✅ on Linux (X11): the scanner finds the laptop's 11-14 networks (`nmcli`, 1.8 s), the same picture as the TTGO, every button event through real X11 key and mouse events (XTest): next, details, previous (long), scan again (long); closing the window ends it, with `sys.exit()`'s status after the script ended; without a display the script runs on unseen. `cargo test`: the drawing, presses and the three tools' outputs (Windows' translated labels too). Not tried: Wayland, Windows and macOS's scans and windows (built by the Desktop workflow); the release binary is 8.6 MB (LTO, stripped; 1.7 MB without `gui`) |
| 8.7 | **The TTGO's analog inputs, simulated** (`micropython-pc/src/analog.rs`): `adc_read`, `adc_mv`, `adc_vref`, `battery_mv` and `machine.ADC` (a PC `machine.py`) on its pins (36, 39; 34 the battery, halved by the divider), through the firmware's ADC conversion; each input a level with a steady, sine, triangle, square or random wave and noise, set in a column of the window (the inputs a script reads, the battery's presets) | `voltmeter.py` on a laptop, unchanged | ✅ on Linux (X11): the voltmeter draws the 36's sine, its min/max/average and the battery (3.95 V, 72 %); LEFT switches to GPIO39 and the column adds its control; the battery's "USB only" turns it to *no battery*. `cargo test`: the conversion both ways, the waves, readings through `adc_*` and `machine.ADC` (a CLI test without a display). Not tried by hand: each slider and wave (the clicks to try them are real X11 events, and other windows were in front) |
| 8.8 | **`machine` on a PC's own hardware** (`micropython-pc/src/devices.rs`, the `_hw` module under `modules/machine.py`): `Pin` through Linux's GPIO character devices (v2 ioctls: lines by number, name or `gpiochipN:L`; modes, pulls, edges for `Pin.irq`, which wake sleeps), `I2C` through i2c-dev (`I2C_RDWR`, or SMBus transfers on an SMBus-only adapter; `i2cdetect`'s probes for `scan()`), `SPI` through spidev, `UART` on serial ports (termios, Linux and macOS); one handle per line, bus or port; errors as `OSError(errno, words)`, with the group to join for a device the user may not open | The boards' scripts on a Raspberry Pi's header, or a PC with a USB-I2C or USB-serial adapter | 🚧 `cargo test`: the kernel structures' layouts and request numbers, a serial port over a pseudo-terminal (Linux, macOS), the errors on every OS; CI (Linux x86_64): `Pin` (outputs, inputs, pulls, edges and their callbacks in a sleep) on `gpio-sim`, `I2C` (scan, registers, ENODEV) on `i2c-stub`; `UART` by hand with a TTGO's REPL (CH9102, `/dev/ttyACM0`, 115200: Ctrl-C, statements answered, the board not reset by the port's opening). Not yet tried: a Raspberry Pi, a real I2C adapter (`I2C_RDWR`), SPI (no device here), Windows' serial ports; PWM, `Timer` |
| 8.9 | **`socket` and `json` on a PC** (`micropython-pc/src/net.rs`, the `_net` module under `modules/socket.py`; the RP2040 port's `json.py`): TCP clients and servers, UDP, IPv4/IPv6, `getaddrinfo`, host names in addresses; timeouts and non-blocking sockets in slices (Ctrl-C stops every wait; a connect waits on its own thread); MicroPython's errno numbers on every OS | The boards' network scripts (servers, clients, JSON APIs) on a laptop | ✅ `cargo test`: a TCP server and its client in one script, UDP both ways, the timeout, non-blocking, refused and DNS errors, JSON over the wire; Linux, macOS and Windows type-check; on Windows (CI, from 8.15) a `recv` with a timeout waited for ever: its timeout was set on a `try_clone()` of the socket, which on Windows has its own (fixed: one handle). `select`/`poll`: 8.15; `ssl`, `urequests`: 8.19 |
| 8.10 | **Folders on a PC** (the core's `FileSystem` gains `has_dirs`, `resolve`, `list_dir`, `stat`, `mkdir`, `rmdir`, `chdir`, `getcwd`, with flat defaults for the boards; `micropython-pc/src/dirfs.rs` implements them): `os.mkdir`/`rmdir`/`chdir`/`getcwd`, `listdir(path)`, paths in `open()`, `import` from the current folder; paths made absolute when used (a file opened before a `chdir` stays put); `..` stops at the root folder; the PC's names (spaces too, not `\` `:` NUL); `EEXIST`, `ENOTEMPTY`, `EISDIR`, `ENOTDIR` | Ordinary desktop scripts and project folders (`lib/`, `data/`) | ✅ `cargo test`: the folders walk-through and the old files test (now with subfolders, `..` kept inside); the core's tests at every level (boards unchanged), the RP2040 and MG24 crates build; Thonny 3.2.7's and 5.0's backend tests pass in Thonny's directory mode (`getcwd()` is `/`; with sets, 8.11) |
| 8.11 | **Sets** (the core, every board): `Kind::Set`, its elements in insertion order, one slot each, found like a dict's keys (the same lookup, and the hash index from 32 elements); `{1, 2}`, `set()`, `{x for ...}`, `in`, iteration, `\| & - ^` and their in-place forms (the set itself changes, as in Python), subsets `<= < >= >`, the methods, `type`/`isinstance`, `repr` (`set()` when empty); unhashable as dict keys or elements | Python code at large; Thonny's directory mode (its listing iterates a set literal) | ✅ `tests/cpython/sets.py` prints what CPython prints, at every feature level (`make levels`, the ARM build too); Thonny 3.2.7 and 5.0 pass in directory mode against `mpy-cli`. ESP32 (`tft,espnow`): +5.8 KB flash code, +0.6 KB IRAM, 24 bytes of RAM. `frozenset` and `{*a, *b}`: 8.18 |
| 8.12 | **`bytearray`** (the core, every board): `Kind::ByteArray`, a heap bytes value (`Value::HBytes`) that changes in place, its length the object's; `bytearray()`, `(n)`, `(bytes)`, `(iterable)`, `(str, enc)`; `ba[i] = x`, `ba[a:b] = data` (any length), `del ba[i]`, `del ba[a:b]`; `append extend insert pop remove clear copy` and bytes' methods; `+=` extends it; slices, `+`, `*` give bytearrays; `repr` `bytearray(b'..')`; unhashable. Slice assignment and deletion for lists too (a `Kind::Slice` key, `Item::SliceKey`). The `*_into` methods: `f.readinto` (files), `socket.readinto` (PC, RP2040), `machine`'s `I2C.readfrom_into`/`readfrom_mem_into`, `UART.readinto`, `SPI.readinto`/`write_readinto` (the boards' `machine.py` and the PC's) | Drivers and protocols that fill buffers: MicroPython's I2C/SPI sensor libraries, `readinto` loops | ✅ `tests/cpython/bytearrays.py` prints what CPython prints (lists' slice assignment too), at every feature level; `files.py` with `readinto`; `tests/machine_module.rs` against the mock board; `mpy-cli`: UART over a pseudo-terminal and sockets on localhost, a 40 000-append stress on a 1 MB heap; the CH585, Black Pill, STM32C5, RP2350 and nRF54 emulators pass (they also found `deepsleep = deepsleep` breaking `import machine` on boards without it, from 7.30's VIBE RADAR change: fixed). machine.py: 58 functions (+5). TTGO firmware (`tft`): +5.6 KB flash code, +1.3 KB flash data, no more IRAM or RAM. `memoryview`: 8.14; `recv_into`, and `UART.readinto` on a TTGO: 8.15. Not yet on hardware: the I2C and SPI `*_into` methods |
| 8.13 | **`struct`** (the core, `full` level: `src/packing.rs`, a core module like `binascii`, so no function slots): `pack`, `unpack`, `pack_into`, `unpack_from` (negative offsets too), `calcsize`; CPython's formats: `<` `>` `!` `=` `@` (native: little-endian, a 32-bit board's sizes, aligned), codes `x c b B ? h H i I l L q Q f d s` with repeat counts, spaces between items; a str or bytes format; range checks as CPython's. Its errors are ValueError/TypeError (CPython's `struct.error`), OverflowError for `Q` above 2\*\*63-1. The core modules also answer to MicroPython's `u` names (`ustruct`, `ubinascii`, `uos`, `usys`, `ugc`, `umath`) | Sensor registers, packets and binary files: what MicroPython's I2C/SPI drivers decode with | ✅ `tests/cpython/structs.py` prints what CPython prints (float values exact in both precisions, so `FLOAT=32` too); a unit test for `ustruct`, the exception types and unpacking `s` values on a 4 KB heap. `Struct` and `iter_unpack`: 8.15. No `e`/`n`/`N`/`P`/`p` |
| 8.14 | **`memoryview`** (the core, every level: `src/views.rs`): `Kind::MemoryView`, laid out like a tuple `(bytes or bytearray, start, stop)` so the collector keeps its base; `mv[i]`, `mv[a:b]` (a view of the same bytes), `mv[i] = x`, `mv[a:b] = data` (the same length) into a bytearray (a view on bytes is read-only); `tobytes hex tolist release`. `bytes_of` and `copy_into` read through a view, so `len`, `==`, `in`, iteration, `bytes()`, `bytearray()`, `f.write`, `struct.unpack`, `binascii` and the boards' functions take one; `f.readinto`, `struct.pack_into`, `socket.readinto` and `machine`'s `*_into` methods fill one (`UART.readinto(buf, n)` reads at most `len(buf)`, as MicroPython). Unlike CPython: a bytearray with views can still be resized (views clamp to what is left), views aren't hashable, `release()` does nothing | A part of a buffer filled in place, without a copy: `readinto(mv[n:])` loops, framing a packet | ✅ `tests/cpython/memoryviews.py` prints what CPython prints, at every level; views in a loop on a 4 KB heap (every level); `tests/machine_module.rs`: `readfrom_into`/`readinto` into views, `writeto` with one; `mpy-cli`: `socket.readinto` into a view and `send` of a view on localhost; the five emulators pass. TTGO firmware (`tft`) with 8.13: +6.4 KB flash code, +1.1 KB flash data, +248 bytes of IRAM, +48 bytes of DRAM; the main stack stays 169.4 KB. CH585: 403.5 of 448 KB of flash. `nbytes`, `readonly`, `obj`: 8.15. No `cast` |
| 8.15 | **More of `struct`, `memoryview` and `socket`**: `struct.iter_unpack(fmt, data)` (a list of tuples), `struct.Struct(fmt)` (`Kind::Struct`, a tuple `(fmt,)`; `pack`, `unpack`, `pack_into`, `unpack_from`, `iter_unpack`, `size`, `format`; its type is `struct.Struct`, so `isinstance` works); `mv.nbytes`, `readonly`, `obj`, `itemsize` (1), `format` (`'B'`); `socket.recv_into`, `recvfrom_into` (PC, RP2040); `select` on a PC (`micropython-pc/modules/select.py` over `_net.ready`: a peek, or an `accept` kept for the next `accept()`): `poll()` objects and `select.select()`, waits in 5 ms steps. A native I/O error (a board's bus) is `OSError(5)`, `[Errno 5] EIO`, as on MicroPython (it was `OSError('I/O error')`, its `errno` a string) | CPython's and MicroPython's APIs that scripts and libraries use: servers that wait on several sockets, records decoded in a loop | ✅ `tests/cpython/structs.py`, `memoryviews.py` print what CPython prints; `mpy-cli`: `recv_into`, `recvfrom_into`, `select` (accept, data, a line kept by `readline`, a closed peer, UDP, timeouts) on localhost; on a TTGO (FERAL KOI, `tft,espnow`, 240 MHz): `struct`, `Struct`, `iter_unpack`, views and their attributes, `UART.readinto` into `memoryview(b)[3:]` over a loopback (TX and RX on GPIO26), `[Errno 5] EIO` for an I2C write to nobody. TTGO firmware (`tft`) with 4.5's OLED driver: +2.3 KB flash code, +12 KB flash data (11 KB of it `ssd1306.py`'s text), the main stack still 169.5 KB; CH585: 406.4 of 448 KB of flash. `select` is sockets only (not `sys.stdin`); not on the RP2040 |
| 8.16 | **Operator methods** (the core, `classes.rs`): `+ - * / // % ** & \| ^ << >>` call `__add__`..., else the right operand's `__radd__`... (`NotImplemented` passes on, a new builtin); `x op= y` tries `__iadd__`... first; `== != < <= > >=` (`__eq__`..., the mirror method of the right operand next, `!=` also as `not __eq__`), so `sorted`, `min`, `max` order instances; `in` (`__contains__`), `-x` (`__neg__`), `~x` (`__invert__`), `abs()` (`__abs__`), truth in `if`/`while`/`not`/`and`/`or`/`bool()` (`__bool__`, else `__len__`), `del x[k]` (`__delitem__`); iteration in `for`, comprehensions, `list()`/`tuple()`/`set()` (`__iter__`, `__next__` until `StopIteration`); `iter()`, `next(it, [default])`. The instance paths are out of the evaluator's frame (`#[inline(never)]`): a Python call's stack is unchanged (`call_user_func` 2736 bytes on the ESP32) | Classes that act like numbers, vectors, containers and iterators, as libraries write them | ✅ `tests/cpython/operators.py` prints what CPython prints (`full` level: its 36 methods are more than `medium`'s 32 function slots), on a TTGO too. Not like CPython: a comparison gives a bool; `==` between lists, `in` on a list and dict keys compare instances by identity; no `__hash__`, `__getattr__`, `__int__`, `__index__`, `__reversed__` |
| 8.17 | **`sys.stdin`, `select` on the boards, `framebuf`**: `sys.stdin` (the core module `_stdin`: one object, no heap) reads what is typed while a script runs: `read(n)` (UTF-8 characters), `read()` (until Ctrl-D), `readline()`; `Interpreter::set_console_input(fn)` gives it a source, and `micropython-port`'s REPL passes every board's `Port::read_byte` (the console's receive buffer). `select` (`micropython-esp32/modules/select.py`, frozen into the ESP32, RP2040 and PC builds) takes anything with `_ready()`: sockets and `sys.stdin`. RP2040 sockets' `_ready()` from the W5500's state and RX size (`lan_sock_state`, `lan_available`). `framebuf` (`src/framebuf.rs`, the `full` level's own feature): `FrameBuffer` in MONO_VLSB, MONO_HLSB, MONO_HMSB with a stride: `fill pixel hline vline line rect fill_rect text scroll blit`; `ssd1306` hands its drawing to one. Modules named `_...` are left out of `help('modules')` | Keyboard control of a running script (Thonny's shell, a terminal), servers that wait on several sockets on the W5500 board, fast drawing on OLEDs | ✅ unit tests (`sys.stdin` from a fake console; framebuf's three formats, stride, `blit`, errors); framebuf against the driver's earlier pure-Python drawing over 1,600 random operations (`mpy-cli`), and `tests/machine_module.rs`; on a TTGO (FERAL KOI, `tft,espnow`, 240 MHz): a key typed while `poll(5000)` waited, `read(4)` with an `é`, `readline()`, `select.select()` timing out; 16 characters 0.9 ms (100 ms before), a 3-row scroll 8.7 ms (734); `ssd1306` 13 function slots (23). TTGO firmware (`tft`) with 8.16: +19.2 KB flash code, -1.3 KB flash data, +1.9 KB IRAM, +456 bytes of DRAM, the main stack 169.1 KB. CH585 (`full` without framebuf): 413.5 of 448 KB of flash. On a PC (`mpy-cli`): `sys.stdin` is stdin, one queue with `input()` and the REPL; input that ends (a pipe) ends the reads with `''`, as CPython's (`Interpreter::set_console_end`), and `select` sees it readable; `cargo test` (a pipe; the raw REPL), and by hand: a 0.5 s late line wakes `poll(3000)`, 2% of a core while waiting. Not yet: the RP2040's `select` on the board, the colour formats, `ellipse`, `poly` |
| 8.18 | **`frozenset`, unpacking in displays** (the core, every board): `Kind::FrozenSet`, laid out and looked up as a set; `frozenset()`, `frozenset(iterable)` (a frozenset given is returned), the methods that don't change a set, `\| & - ^` and their in-place forms making a new one (the left operand's type, as in CPython), `==` with sets, subsets; hashable (a hash of its elements' hashes, whatever their order), so a dict key or a set's element; `repr` `frozenset({1, 2})`. `[*a, x]`, `(*a, x)`, `{*a, x}`, `{**d, 'k': v}`: the parser's `Spread`, `Grow(n)` and `Freeze` items (a tuple is built as a list, then frozen) | Python code at large: sets of sets, sets as dict keys, merging lists and dicts in one expression | ✅ `tests/cpython/unpacking.py` prints what CPython 3.8 prints, at every feature level (`make levels`); the CH585 (2.9 KB more flash: 416.4 of 448 KB), STM32C5, RP2350, F411 and nRF54 emulators pass; the TTGO firmware (`tft`) builds, its main stack still 169.1 KB. Not yet: starred assignment (`a, *rest = x`), `*` in a tuple without brackets (`x = *a, 1`) |
| 8.19 | **`ssl` and `urequests` on a PC** (`micropython-pc/src/tls.rs`, `_net.tls_wrap`, `modules/ssl.py`, `modules/urequests.py`): TLS client sockets with rustls (TLS 1.2 and 1.3; `ring`'s cryptography), MicroPython's `ssl` API (`wrap_socket`, `SSLContext`, `getpeercert(True)`); the TLS socket is a `_net` handle, so `send`, `recv`, `select` (POLLIN for decrypted text only, not a session ticket), timeouts and Ctrl-C work as for TCP; a server that ends without `close_notify` ends the stream. Certificates not checked by default (as MicroPython's and the RP2040's); `CERT_REQUIRED` against Mozilla's roots (`webpki-roots`) or `cadata` (DER, several DER, or PEM). `urequests` over `socket` and `ssl`, the RP2040's API | The boards' HTTPS scripts (web APIs, `urequests.get('https://...')`) on a laptop | ✅ `cargo test`: a TLS server on localhost (`tests/tls`: a test CA and a `localhost` certificate) — unchecked and checked (with `cadata`, by name and by IP), refused without the CA and for another name, `SSLContext`, `select` and a timeout on a TLS socket, the end without `close_notify`, `urequests` over https and http (JSON both ways, headers); DER/PEM parsing. By hand: `https://example.com/` (105 ms), badssl.com's expired, self-signed, wrong-host and untrusted-root certificates refused with `CERT_REQUIRED` and taken without, a TLS 1.2-only server; TLS 1.0 refused. mpy-cli (release, Linux x86_64): 10.7 MB (+2 MB). CI: clang put on the PATH for `ring` on Windows ARM64. Not yet: TLS servers (`server_side`), client certificates. Redirects: 8.20; `bytes % args` (a script's `b'...%s' % x`, found here): 8.22 |
| 8.20 | **`urequests` as micropython-lib's, `property`, base64** (`micropython-pc/modules/urequests.py`; the core: `Kind::Property` in `classes.rs`, `binascii` in `bytes.rs`, `rfind`): redirects followed (301-303 as a GET, 307/308 the same request, relative `Location`s, up to 10, `allow_redirects=False`; Basic auth not sent on to another server), chunked bodies, `auth=(user, password)`, `stream=True` (`r.raw`), `r.url`, `r.ok`, the caller's `headers` dict left alone; `content` and `text` are properties read once. In the core, for every board: `property` (`@property`, `@x.setter`, `@x.getter`, `property(get, set)`; a property is read and set before the instance's own attributes, as in Python; read-only ones raise AttributeError), `binascii.b2a_base64`/`a2b_base64` (CPython's padding errors, characters outside the alphabet skipped), `str.rfind(sub[, start[, end]])`, `bytes.rfind` | MicroPython drivers' `@property` (a sensor's `temperature`), web APIs behind redirects and passwords | ✅ `tests/cpython/properties.py` and `base64.py` print what CPython 3.8 prints; `cargo test` (mpy-cli): the local servers redirect (absolute and relative paths, 303 after a POST, 307 keeping a PUT's JSON and auth, another server without the auth, a loop), answer in chunks, and a streamed body. By hand: `http://github.com/` (to https), httpbin.org's `redirect/3`, `relative-redirect/2`, `basic-auth`, `bytes/2000` streamed. A function has at most 8 parameters, so `request`'s `timeout` and `allow_redirects` come in `**options` |
| 8.21 | **Multiple inheritance** (the core, every board with classes: `classes.rs`, the parser's `class C(A, B):`): a class is `(name, base, dict, mro)`; with several bases `base` is their tuple and `mro` the classes after the class in CPython's C3 order (made with the class: fixed arrays, no heap until the result), `None` with one base (the chain of bases, as before: no extra heap for single inheritance). Lookups, `isinstance`, `except`, a property's and a method's owner go through the order; `super()` is `(the method's class, self)` and looks after that class in the order of `self`'s class, so a diamond's shared base runs once and cooperative `__init__(**rest)` chains end at `object.__init__` (nothing). An exception class with a mixin (`class E(Coded, ValueError)`). Up to 8 bases, 16 classes in an order | MicroPython libraries' mixins and cooperative classes (drivers sharing a bus mixin, `asyncio`-style base classes) | ✅ `tests/cpython/inheritance.py` prints what CPython 3.8 prints: a diamond's `__init__` order, methods and `super()` chains both ways round, mixins with `__repr__` and class attributes, keyword arguments passed along cooperative `__init__`s, classmethods along the order, an exception class with a mixin, a property from a mixin, `TypeError` for an order that can't be made and a repeated base; `make levels`; the emulated boards' checks and a diamond on the CH585's (`BCA`; its flash 426.1 of 448 KB, +4.6 KB). Found on the way: `self.x, self.y = x, y` (unpacking into attributes) isn't supported yet |
| 8.22 | **Text methods of bytes, `bytes % args`** (the core, every board: `src/bytes_text.rs`; `%` in `format.rs`): bytes and bytearray get `split` (on white space or a separator, `maxsplit`), `join`, `strip`/`lstrip`/`rstrip` (white space or given bytes), `replace` (an empty `old` too), `upper`/`lower`, `count`, `find`/`rfind`/`index`/`rindex` with start and end, `partition`/`rpartition`, `isdigit`/`isalpha`/`isspace`/`isalnum`/`isupper`/`islower` — ASCII's letters and white space, as CPython; a bytearray's results are bytearrays, a literal's pieces no copies. `b'...' % args` (`medium` level up) through the string formatter, its pieces joined as bytes: `%s`/`%b` bytes-like only (with width and precision), `%c` an int 0-255 or one byte (OverflowError above), `%(key)s` with bytes keys, `%d %x %o %r %a`. Strings get `index`, `rindex`, `partition`, `rpartition` | Protocol code that parses and builds bytes (HTTP heads, serial and sensor lines, MQTT topics) without decoding to str | ✅ `tests/cpython/bytes_text.py` prints what CPython 3.8 prints (each method on bytes and bytearray, their edge cases and errors, an HTTP head taken apart, `%` with every conversion and its errors, the new str methods); `make levels`; the emulated boards' checks and the methods on the CH585's (its flash: 433.6 of 448 KB, +7.5 KB; 14 KB left) |

Later (the deep plan): sizes chosen at run time; a TTGO simulator window (`display`, `buttons`, ESP-NOW over UDP) for VIBE RADAR on two laptops;
WebAssembly for a browser playground; generators.

## Recommended order

1. **1.1, 1.2, 1.4**: calls in expressions, line numbers, step limit. Small, and later work depends on them.
2. **2.1–2.3**: control flow, comparisons, bitwise operators. After this, real firmware scripts become possible.
3. **3.1–3.2 and 4.2**: time, GPIO, script from a file. A usable product: a `main.py` that blinks, reads buttons and loops.
4. **4.1**: REPL. Then I²C and ADC (3.3–3.4), with fuzzing and firmware CI (1.3, 1.5) in parallel.
