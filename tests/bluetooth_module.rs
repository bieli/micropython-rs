//! The firmware's frozen `bluetooth` module (micropython-esp32/modules/
//! bluetooth.py, with machine.py's event loop) against a mock radio:
//! MicroPython-style BLE scanning code must turn into the right `ble_*`
//! calls and get its `_IRQ_SCAN_RESULT` / `_IRQ_SCAN_DONE` events as on
//! MicroPython, held back by `machine.disable_irq()`.
#![cfg(all(feature = "modules", feature = "classes", feature = "format"))]

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Interpreter, Output, Returns};
use std::collections::VecDeque;
use std::fmt::Write;

const FROZEN: &[(&str, &str)] = &[
    (
        "bluetooth",
        include_str!("../micropython-esp32/modules/bluetooth.py"),
    ),
    (
        "machine",
        include_str!("../micropython-esp32/modules/machine.py"),
    ),
    // A clock the test sets (ble_thermometers.py stamps what it hears)
    (
        "time",
        "_now = [100000]\ndef ticks_ms():\n    return _now[0]\ndef ticks_diff(a, b):\n    return a - b\n",
    ),
];

/// Names and argument counts as in the firmware's table (board.rs).
const FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", ""),
    // (machine.py takes these at import)
    HwFn::new("reset", "", ""),
    HwFn::new("reset_cause", "", ""),
    HwFn::new("unique_id", "", "").returning_bytes(),
    HwFn::with_args("ble_active", 0, 1, "[on]", ""),
    HwFn::new(
        "ble_scan",
        "duration_ms, interval_us, window_us, active",
        "",
    ),
    HwFn::new("ble_event", "", "").returning_values(),
    HwFn::new("ble_irq", "on", ""),
    HwFn::new("ble_scanning", "", ""),
    HwFn::new("ble_dropped", "", ""),
    HwFn::new("ble_mac", "", "").returning_bytes(),
    HwFn::new(
        "ble_advertise",
        "interval_us, adv, set_adv, resp, set_resp",
        "",
    ),
    HwFn::new("ble_advertising", "", ""),
    HwFn::new("ble_connect", "addr_type, addr, timeout_ms", ""),
    HwFn::new("ble_disconnect", "conn", ""),
    HwFn::new("ble_gattc", "op, conn, a, b, data", ""),
];

/// One advertising report: (address type, address, advertising type, RSSI,
/// data).
type Report = (i64, [u8; 6], i64, i64, &'static [u8]);

const THERMOMETER: Report = (
    0,
    [0xa4, 0xc1, 0x38, 0xe9, 0x76, 0x99],
    0,
    -63,
    b"\x02\x01\x06\x0b\x09ATC_E97699",
);
const PHONE: Report = (
    1,
    [0x4c, 0x11, 0x22, 0x33, 0x44, 0x55],
    3,
    -88,
    b"\x05\xff\x4c\x00\x10\x05",
);

#[derive(Default)]
struct MockRadio {
    log: String,
    active: bool,
    irq: bool,
    scanning: bool,
    /// What the radio has for the script: a report, or `None` for the end of
    /// a scan
    events: VecDeque<Option<Report>>,
    /// Connection and GATT events: (IRQ, integers, bytes)
    gatt: VecDeque<(i64, Vec<i64>, Option<Vec<u8>>)>,
}

fn show(args: &[Arg<'_>]) -> String {
    let parts: Vec<String> = args
        .iter()
        .map(|a| match a {
            Arg::Int(n) => n.to_string(),
            Arg::Float(f) => f.to_string(),
            Arg::Str(s) => format!("{:?}", s),
            Arg::Bytes(b) => format!("b{:?}", b),
        })
        .collect();
    parts.join(",")
}

impl HardwareBridge for MockRadio {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        writeln!(self.log, "{}({})", name, show(args)).unwrap();
        let int = |i: usize| args[i].int();
        match name {
            "sleep_ms" => Ok(None),
            "ble_active" => {
                if let Some(on) = args.first() {
                    self.active = on.int()? != 0;
                    if !self.active {
                        self.events.clear();
                        self.scanning = false;
                    }
                }
                Ok(Some(self.active as i64))
            }
            "ble_scan" => {
                if !self.active {
                    return Err(Error::IoError);
                }
                if self.scanning {
                    self.events.push_back(None);
                    self.scanning = false;
                }
                if int(0)? >= 0 {
                    // The scan finds the two devices, then ends
                    self.events.extend([Some(THERMOMETER), Some(PHONE), None]);
                }
                Ok(None)
            }
            "ble_irq" => {
                self.irq = int(0)? != 0;
                Ok(None)
            }
            "ble_scanning" => Ok(Some(self.scanning as i64)),
            // A device at a4:c1:38:e9:76:99 with a battery service (handles
            // 12-15: the level's value at 14, 97 %) and Device Information
            "ble_connect" => {
                let addr = args[1].bytes()?.to_vec();
                if addr == [0xa4, 0xc1, 0x38, 0xe9, 0x76, 0x99] {
                    self.gatt.push_back((7, vec![0, int(0)?], Some(addr)));
                } else {
                    self.gatt.push_back((8, vec![65535, int(0)?], Some(addr)));
                }
                Ok(None)
            }
            "ble_disconnect" => {
                self.gatt.push_back((
                    8,
                    vec![int(0)?, 0],
                    Some(vec![0xa4, 0xc1, 0x38, 0xe9, 0x76, 0x99]),
                ));
                Ok(Some(1))
            }
            "ble_gattc" => {
                let (op, conn, a) = (int(0)?, int(1)?, int(2)?);
                let filter = args[4].bytes()?.to_vec();
                match op {
                    0 => {
                        for (start, end, uuid) in
                            [(12, 15, vec![0x0f, 0x18]), (16, 26, vec![0x0a, 0x18])]
                        {
                            if filter.is_empty() || filter == uuid {
                                self.gatt.push_back((9, vec![conn, start, end], Some(uuid)));
                            }
                        }
                        self.gatt.push_back((10, vec![conn, 0], None));
                    }
                    1 => {
                        self.gatt
                            .push_back((11, vec![conn, 15, 14, 0x12], Some(vec![0x19, 0x2a])));
                        self.gatt.push_back((12, vec![conn, 0], None));
                    }
                    2 => {
                        self.gatt.push_back((15, vec![conn, a], Some(vec![97])));
                        self.gatt.push_back((16, vec![conn, a, 0], None));
                    }
                    4 => self.gatt.push_back((17, vec![conn, a, 0], None)),
                    _ => {}
                }
                Ok(None)
            }
            "ble_advertise" => {
                if !self.active {
                    return Err(Error::IoError);
                }
                Ok(None)
            }
            "ble_dropped" => Ok(Some(0)),
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_bytes(
        &mut self,
        name: &str,
        _args: &[Arg<'_>],
        out: &mut [u8],
    ) -> Result<usize, Error> {
        match name {
            "ble_mac" => {
                out[..6].copy_from_slice(&[0xf8, 0xb3, 0xb7, 0xa1, 0x7f, 0x8e]);
                Ok(6)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_values(
        &mut self,
        _module: Option<&str>,
        name: &str,
        _args: &[Arg<'_>],
        out: &mut Returns<'_>,
    ) -> Result<(), Error> {
        assert_eq!(name, "ble_event");
        if let Some((code, ints, data)) = self.gatt.pop_front() {
            out.begin_tuple()?;
            out.int(code)?;
            for v in ints {
                out.int(v)?;
            }
            if let Some(d) = data {
                out.bytes(&d)?;
            }
            return out.end();
        }
        match self.events.pop_front() {
            None => out.none(),
            Some(None) => {
                out.begin_tuple()?;
                out.int(6)?;
                out.end()
            }
            Some(Some((addr_type, addr, adv_type, rssi, data))) => {
                out.begin_tuple()?;
                out.int(5)?;
                out.int(addr_type)?;
                out.bytes(&addr)?;
                out.int(adv_type)?;
                out.int(rssi)?;
                out.bytes(data)?;
                out.end()
            }
        }
    }

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }

    /// The board constants machine.py takes at import
    fn constants(&self) -> &[(&'static str, i64)] {
        &[
            ("PWRON_RESET", 1),
            ("HARD_RESET", 2),
            ("WDT_RESET", 3),
            ("DEEPSLEEP_RESET", 4),
            ("SOFT_RESET", 5),
            ("I2C_SDA", 21),
            ("I2C_SCL", 22),
        ]
    }

    /// As the firmware's: event 200 while the script has a handler and the
    /// radio has something for it
    fn poll_event(&mut self) -> Option<i64> {
        (self.irq && !(self.events.is_empty() && self.gatt.is_empty())).then_some(200)
    }
}

struct Text(String);

impl Output for Text {
    fn write_str(&mut self, s: &str) {
        self.0.push_str(s);
    }
}

/// Runs `script`; returns (printed text, radio log).
fn run(script: &str) -> (String, String) {
    let mut out = Text(String::new());
    let mut radio = MockRadio::default();
    let mut heap = vec![0u8; 32 * 1024];
    let mut slots = [None; 96];
    let mut vm = Interpreter::with_hardware(&mut out, &mut radio)
        .with_heap(&mut heap)
        .with_frozen_modules(FROZEN)
        .with_func_slots(&mut slots);
    if let Err(err) = vm.eval(script) {
        let mut message = Text(String::new());
        vm.write_exception(err, &mut message);
        panic!("{} at line {:?}", message.0, vm.error_line());
    }
    let _ = vm;
    (out.0, radio.log)
}

/// MicroPython's scanning example: the handler gets each report (address
/// type, address, advertising type, RSSI, data), then the scan's end.
#[test]
fn scan_with_irq_events() {
    let (out, log) = run("import bluetooth\n\
         ble = bluetooth.BLE()\n\
         print(ble.active(), ble.active(True), ble.active())\n\
         print(ble.config('mac'))\n\
         seen = []\n\
         def irq(event, data):\n\
         \x20   if event == 5:\n\
         \x20       addr_type, addr, adv_type, rssi, adv_data = data\n\
         \x20       seen.append((bytes(addr).hex(), addr_type, adv_type, rssi, len(adv_data)))\n\
         \x20   elif event == 6:\n\
         \x20       seen.append('done')\n\
         ble.irq(irq)\n\
         ble.gap_scan(2000, 30000, 30000, True)\n\
         sleep_ms(10)\n\
         for s in seen:\n\
         \x20   print(s)\n\
         ble.gap_scan(None)\n\
         ble.irq(None)\n\
         ble.active(False)\n\
         try:\n\
         \x20   ble.gap_scan(1000)\n\
         except OSError as e:\n\
         \x20   print('inactive:', e.args[0])\n");
    assert_eq!(
        out,
        "False True True\n\
         (0, b'\\xf8\\xb3\\xb7\\xa1\\x7f\\x8e')\n\
         ('a4c138e97699', 0, 0, -63, 15)\n\
         ('4c1122334455', 1, 3, -88, 6)\n\
         done\n\
         inactive: 1\n"
    );
    assert!(
        log.contains("ble_irq(1)\nble_active()\nble_scan(2000,30000,30000,1)\n"),
        "{}",
        log
    );
    // MicroPython's defaults: 1.28 s interval, 11.25 ms window, passive
    let (_, log) = run(
        "import bluetooth\nb = bluetooth.BLE()\nb.active(True)\nb.gap_scan(500)\nb.gap_scan(None)\n",
    );
    assert!(
        log.contains("ble_active()\nble_scan(500,1280000,11250,0)\nble_scan(-1,0,0,0)\n"),
        "{}",
        log
    );
}

/// `machine.disable_irq()` holds the events back until `enable_irq()`, so a
/// script can draw without a handler running on top of it.
#[test]
fn events_wait_for_enable_irq() {
    let (out, _) = run("import bluetooth, machine\n\
         ble = bluetooth.BLE()\n\
         ble.active(True)\n\
         got = []\n\
         ble.irq(lambda event, data: got.append(event))\n\
         state = machine.disable_irq()\n\
         ble.gap_scan(1000)\n\
         x = 1\n\
         y = 2\n\
         print('held', got)\n\
         machine.enable_irq(state)\n\
         z = 3\n\
         print('after', got)\n");
    assert_eq!(out, "held []\nafter [5, 5, 6]\n");
}

/// The thermometer app's decoders (scripts/ble_thermometers.py, from its
/// entry layout to `rebuild`) in this interpreter: a real ATC1441
/// advertisement (captured from an ATC_E97699), a stock Xiaomi one, and
/// pvvx, BTHome v2, MiBeacon and Govee packets.
#[test]
fn thermometer_decoders() {
    let app = include_str!("../micropython-esp32/scripts/ble_thermometers.py");
    let start = app.find("S_NAME = 0").unwrap();
    let end = app.find("def rebuild").unwrap();
    let script = format!(
        "{}\n\
         import binascii\n\
         def run(hexdata):\n\
         \x20   s = ['', '', None, None, None, None, 0, 0, None, None, None]\n\
         \x20   decode(s, binascii.unhexlify(hexdata))\n\
         \x20   print(s[:6])\n\
         run('10161a18a4c138e9769900d92c530b8ae2')\n\
         run('020106111695fe30585b05013764a238c1a4280100')\n\
         run('0b094c5957534430334d4d43')\n\
         run('12161a18000000000000bb08a011ab0b570500')\n\
         run('0e16d2fc400007015d02f3fd030618')\n\
         run('151695fe5050aa01070000000000000d1004ea000002')\n\
         run('09ff88ec000349a04d00')\n\
         run('09ff88ec0080cc793c00')\n\
         run('0d16d2fc400004016409020c5211')\n\
         run('0f16d2fc400005016409030cf60f3a01')\n",
        &app[start..end]
    );
    let (out, _) = run(&script);
    assert_eq!(
        out,
        "['', 'ATC', 21.7, 44, 83, 2954]\n\
         ['', 'Xiaomi, encrypted', None, None, None, None]\n\
         ['LYWSD03MMC', '', None, None, None, None]\n\
         ['', 'pvvx', 22.35, 45.12, 87, 2987]\n\
         ['', 'BTHome', -5.25, 61.5, 93, None]\n\
         ['', 'Xiaomi', 23.4, 51.2, None, None]\n\
         ['', 'Govee', 21.5, 45.6, 77, None]\n\
         ['', 'Govee', -5.2, 34.5, 60, None]\n\
         ['', 'BTHome', None, None, 100, 4434]\n\
         ['', 'BTHome', None, None, 100, 4086]\n"
    );
}

/// A relay's pvvx frame (micropython-nrf52/scripts/ble_relay.py: from its own
/// address, the sensor's MAC inside) lands under the sensor's MAC, marked
/// "relay"; once the sensor is heard itself, its own reading stays.
#[test]
fn thermometer_relay_frames() {
    let app = include_str!("../micropython-esp32/scripts/ble_thermometers.py");
    let start = app.find("S_NAME = 0").unwrap();
    let end = app.find("def title").unwrap();
    let script = format!(
        "import time\n\
         import binascii\n\
         SCAN_MS = 5000\n\
         FORGET_MS = 120000\n\
         MAX_SENSORS = 20\n\
         ROWS = 3\n\
         {}\n\
         relay = binascii.unhexlify('e4c138e97699')\n\
         sensor = binascii.unhexlify('a4c138e97699')\n\
         frame = binascii.unhexlify('12161a189976e938c1a45c08c012890b5301000b094154435f45393736393939')\n\
         def show():\n\
         \x20   for a in sensors:\n\
         \x20       print(binascii.hexlify(a), sensors[a][:7])\n\
         irq(5, (1, relay, 3, -50, frame))\n\
         rebuild()\n\
         show()\n\
         time._now[0] = 103000\n\
         irq(5, (0, sensor, 0, -70, binascii.unhexlify('10161a18a4c138e9769900d92c530b8ae2')))\n\
         rebuild()\n\
         time._now[0] = 104000\n\
         irq(5, (1, relay, 3, -50, frame))\n\
         rebuild()\n\
         show()\n",
        &app[start..end]
    );
    let (out, _) = run(&script);
    assert_eq!(
        out,
        "b'a4c138e97699' ['ATC_E97699', 'relay', 21.4, 48.0, 83, 2953, -50]\n\
         b'a4c138e97699' ['ATC_E97699', 'ATC', 21.7, 44, 83, 2954, -70]\n"
    );
}

/// `gap_advertise` as on MicroPython: data kept when `None` is given, `None`
/// for the interval stops, bytes-like data, and EPERM while inactive.
#[test]
fn advertising() {
    let (out, log) = run("import bluetooth\n\
         ble = bluetooth.BLE()\n\
         try:\n\
         \x20   ble.gap_advertise(100000, b'x')\n\
         except OSError as e:\n\
         \x20   print('inactive:', e.args[0])\n\
         ble.active(True)\n\
         ble.gap_advertise(500000, b'\\x02\\x01\\x06', resp_data=bytearray(b'\\x03\\x09hi'))\n\
         ble.gap_advertise(250000)\n\
         ble.gap_advertise(None)\n\
         ble.active(False)\n\
         ble.gap_advertise(None)\n");
    assert_eq!(out, "inactive: 1\n");
    assert!(
        log.contains(
            "ble_advertise(500000,b[2, 1, 6],1,b[3, 9, 104, 105],1)\n\
             ble_active()\n\
             ble_advertise(250000,b[],0,b[],0)\n\
             ble_active()\n\
             ble_advertise(-1,b[],0,b[],0)\n\
             ble_active(0)\n\
             ble_active()\n"
        ),
        "{}",
        log
    );
}

/// The central's calls as on MicroPython: connect, discover (UUIDs as
/// `bluetooth.UUID`, a filter), read, write, disconnect, a connection that
/// doesn't happen; and `bluetooth.UUID` itself.
#[test]
fn gatt_client() {
    let (out, log) = run(
        "import bluetooth\n\
         ble = bluetooth.BLE()\n\
         ble.active(True)\n\
         got = []\n\
         ble.irq(lambda event, data: got.append((event, data)))\n\
         ble.gap_connect(0, b'\\x01\\x02\\x03\\x04\\x05\\x06', 1000)\n\
         ble.gap_connect(0, bytearray(b'\\xa4\\xc1\\x38\\xe9\\x76\\x99'))\n\
         ble.gattc_discover_services(0)\n\
         ble.gattc_discover_services(0, bluetooth.UUID(0x180A))\n\
         ble.gattc_discover_characteristics(0, 12, 15)\n\
         ble.gattc_read(0, 14)\n\
         ble.gattc_write(0, 15, b'\\x01\\x00', 1)\n\
         ble.gattc_write(0, 15, b'\\x00\\x00')\n\
         print(ble.gap_disconnect(0))\n\
         x = 1\n\
         for e in got:\n\
         \x20   print(e)\n\
         print(got[2][1][3] == bluetooth.UUID(0x180F), got[2][1][3] == 0x180F, got[2][1][3] == bluetooth.UUID(0x180A))\n\
         u = bluetooth.UUID('6e400001-b5a3-f393-e0a9-e50e24dcca9e')\n\
         print(u, bluetooth.UUID(0x2A19), bluetooth.UUID(b'\\x19\\x2a') == bluetooth.UUID(0x2a19), len(u._b))\n\
         try:\n\
         \x20   bluetooth.UUID(b'xyz')\n\
         except ValueError:\n\
         \x20   print('bad UUID')\n",
    );
    assert_eq!(
        out,
        "True\n\
         (8, (65535, 0, b'\\x01\\x02\\x03\\x04\\x05\\x06'))\n\
         (7, (0, 0, b'\\xa4\\xc18\\xe9v\\x99'))\n\
         (9, (0, 12, 15, UUID(0x180f)))\n\
         (9, (0, 16, 26, UUID(0x180a)))\n\
         (10, (0, 0))\n\
         (9, (0, 16, 26, UUID(0x180a)))\n\
         (10, (0, 0))\n\
         (11, (0, 15, 14, 18, UUID(0x2a19)))\n\
         (12, (0, 0))\n\
         (15, (0, 14, b'a'))\n\
         (16, (0, 14, 0))\n\
         (17, (0, 15, 0))\n\
         (8, (0, 0, b'\\xa4\\xc18\\xe9v\\x99'))\n\
         True True False\n\
         UUID('6e400001-b5a3-f393-e0a9-e50e24dcca9e') UUID(0x2a19) True 16\n\
         bad UUID\n"
    );
    assert!(
        log.contains(
            "ble_gattc(0,0,1,65535,b[])\n\
             ble_gattc(0,0,1,65535,b[10, 24])\n\
             ble_gattc(1,0,12,15,b[])\n\
             ble_gattc(2,0,14,0,b[])\n\
             ble_gattc(4,0,15,0,b[1, 0])\n\
             ble_gattc(3,0,15,0,b[0, 0])\n"
        ),
        "{}",
        log
    );
}
