//! The firmware's frozen `espnow` module (micropython-esp32/modules/espnow.py)
//! against a mock radio: MicroPython-style `espnow.ESPNow` code must turn
//! into the right `espnow_*` calls and give results like MicroPython's.
#![cfg(all(feature = "modules", feature = "classes", feature = "format"))]

use micropython_rs::{Arg, Error, HardwareBridge, HwFn, Interpreter, Output, Returns};
use std::collections::VecDeque;
use std::fmt::Write;

const ESPNOW: &str = include_str!("../micropython-esp32/modules/espnow.py");
const NETWORK: &str = include_str!("../micropython-esp32/modules/network.py");
const FROZEN: &[(&str, &str)] = &[("espnow", ESPNOW), ("network", NETWORK)];

const FUNCTIONS: &[HwFn] = &[
    HwFn::new("sleep_ms", "ms", ""),
    HwFn::new("ticks_ms", "", ""),
    HwFn::new("ticks_diff", "new, old", ""),
    HwFn::with_args("wifi_active", 0, 1, "[on]", ""),
    HwFn::with_args("wifi_channel", 0, 1, "[channel]", ""),
    HwFn::with_args("wifi_protocol", 0, 1, "[bits]", ""),
    HwFn::with_args("espnow_active", 0, 1, "[on]", ""),
    HwFn::new("espnow_send", "mac, msg, sync", ""),
    HwFn::new("espnow_recv", "", "").returning_values(),
    HwFn::new("espnow_any", "", ""),
    HwFn::new("espnow_add_peer", "mac, lmk, channel, ifidx, encrypt", ""),
    HwFn::new("espnow_mod_peer", "mac, lmk, channel, ifidx, encrypt", ""),
    HwFn::new("espnow_del_peer", "mac", ""),
    HwFn::new("espnow_get_peer", "mac", "").returning_values(),
    HwFn::new("espnow_get_peers", "", "").returning_values(),
    HwFn::new("espnow_peer_count", "", "").returning_values(),
    HwFn::new("espnow_set_pmk", "pmk", ""),
    HwFn::new("espnow_stats", "", "").returning_values(),
    HwFn::new("espnow_rate", "rate", ""),
];

const PEER: [u8; 6] = [0x24, 0x0a, 0xc4, 0x12, 0x34, 0x56];
const BROADCAST: [u8; 6] = [0xff; 6];

/// A peer as the firmware keeps it: (mac, lmk, channel, ifidx, encrypt)
type Peer = ([u8; 6], Vec<u8>, i64, i64, bool);

/// A radio with a clock that `sleep_ms` moves on; a message arrives from
/// `PEER` once the clock reaches each `(ms, msg)` of `incoming`.
#[derive(Default)]
struct MockRadio {
    log: String,
    now_ms: i64,
    wlan: bool,
    espnow: bool,
    channel: i64,
    /// The station's WIFI_PROTOCOL_* bits (0: the driver's default, b/g/n)
    protocol: i64,
    /// (mac, lmk, channel, ifidx, encrypt)
    peers: Vec<Peer>,
    incoming: VecDeque<(i64, &'static [u8])>,
}

impl MockRadio {
    fn waiting(&self) -> bool {
        self.incoming
            .front()
            .is_some_and(|&(at, _)| at <= self.now_ms)
    }
}

fn show(args: &[Arg<'_>]) -> String {
    let shown: Vec<String> = args
        .iter()
        .map(|a| match a {
            Arg::Str(s) => format!("{:?}", s),
            Arg::Int(n) => n.to_string(),
            Arg::Bytes(b) => format!("{:02x?}", b),
            Arg::Float(f) => f.to_string(),
        })
        .collect();
    shown.join(",")
}

impl HardwareBridge for MockRadio {
    fn call_args(&mut self, name: &str, args: &[Arg<'_>]) -> Result<Option<i64>, Error> {
        if !matches!(name, "sleep_ms" | "ticks_ms" | "ticks_diff" | "espnow_any") {
            writeln!(self.log, "{}({})", name, show(args)).unwrap();
        }
        match name {
            "sleep_ms" => {
                self.now_ms += args[0].int()?;
                Ok(None)
            }
            "ticks_ms" => Ok(Some(self.now_ms)),
            "ticks_diff" => Ok(Some(args[0].int()? - args[1].int()?)),
            "wifi_active" => {
                if let Some(on) = args.first() {
                    self.wlan = on.int()? != 0;
                }
                Ok(Some(self.wlan as i64))
            }
            "wifi_protocol" => {
                if let Some(bits) = args.first() {
                    // As the firmware: b, b/g, b/g/n, each with or without LR
                    let bits = bits.int()?;
                    if bits <= 0 || !matches!(bits & !8, 0 | 1 | 3 | 7) {
                        return Err(Error::ValueError);
                    }
                    self.protocol = bits;
                }
                Ok(Some(if self.protocol == 0 { 7 } else { self.protocol }))
            }
            "wifi_channel" => {
                if let Some(ch) = args.first() {
                    self.channel = ch.int()?;
                }
                Ok(Some(self.channel))
            }
            "espnow_active" => {
                if let Some(on) = args.first() {
                    let on = on.int()? != 0;
                    if on && !self.wlan {
                        return Err(Error::IoError);
                    }
                    self.espnow = on;
                    self.peers.clear();
                }
                Ok(Some(self.espnow as i64))
            }
            "espnow_send" => {
                let mac = args[0].bytes()?;
                if args[1].bytes()?.len() > 250 {
                    return Err(Error::ValueError);
                }
                if !self.peers.iter().any(|p| p.0 == mac) {
                    return Err(Error::IoError); // ESP_ERR_ESPNOW_NOT_FOUND
                }
                // Only PEER acknowledges; a broadcast always succeeds
                Ok(Some((mac == PEER || mac == BROADCAST) as i64))
            }
            "espnow_any" => Ok(Some(self.waiting() as i64)),
            "espnow_add_peer" | "espnow_mod_peer" => {
                let mac: [u8; 6] = args[0].bytes()?.try_into().map_err(|_| Error::ValueError)?;
                let peer = (
                    mac,
                    args[1].bytes()?.to_vec(),
                    args[2].int()?,
                    args[3].int()?,
                    args[4].int()? != 0,
                );
                let found = self.peers.iter().position(|p| p.0 == mac);
                match (name, found) {
                    ("espnow_add_peer", None) => self.peers.push(peer),
                    ("espnow_mod_peer", Some(i)) => self.peers[i] = peer,
                    _ => return Err(Error::IoError),
                }
                Ok(None)
            }
            "espnow_del_peer" => {
                let mac = args[0].bytes()?;
                let i = self
                    .peers
                    .iter()
                    .position(|p| p.0 == mac)
                    .ok_or(Error::IoError)?;
                self.peers.remove(i);
                Ok(None)
            }
            "espnow_rate" => {
                // ESP-IDF's wifi_phy_rate_t (no 4), as the firmware checks it
                match args[0].int()? {
                    // ESP-IDF refuses the LR rates without MODE_LR
                    41 | 42 if self.protocol & 8 == 0 => Err(Error::IoError),
                    0..=3 | 5..=31 | 41 | 42 if self.espnow => Ok(None),
                    0..=3 | 5..=31 | 41 | 42 => Err(Error::IoError),
                    _ => Err(Error::ValueError),
                }
            }
            "espnow_set_pmk" => {
                if args[0].bytes()?.len() != 16 {
                    return Err(Error::ValueError);
                }
                Ok(None)
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn call_values(
        &mut self,
        _module: Option<&str>,
        name: &str,
        args: &[Arg<'_>],
        out: &mut Returns<'_>,
    ) -> Result<(), Error> {
        let peer = |out: &mut Returns<'_>, p: &Peer| {
            out.begin_tuple()?;
            out.bytes(&p.0)?;
            out.bytes(if p.1.is_empty() { &[0; 16] } else { &p.1[..] })?;
            out.int(p.2)?;
            out.int(p.3)?;
            out.bool(p.4)?;
            out.end()
        };
        match name {
            "espnow_recv" => {
                if !self.waiting() {
                    return out.none();
                }
                let (_, msg) = self.incoming.pop_front().unwrap();
                out.begin_tuple()?;
                out.bytes(&PEER)?;
                out.bytes(msg)?;
                out.int(-52)?;
                out.end()
            }
            "espnow_get_peer" => {
                let mac = args[0].bytes()?;
                let p = self
                    .peers
                    .iter()
                    .find(|p| p.0 == mac)
                    .ok_or(Error::IoError)?;
                peer(out, p)
            }
            // Unicast peers only, like the driver's list
            "espnow_get_peers" => {
                out.begin_tuple()?;
                for p in self.peers.iter().filter(|p| p.0 != BROADCAST) {
                    peer(out, p)?;
                }
                out.end()
            }
            "espnow_peer_count" => {
                out.begin_tuple()?;
                out.int(self.peers.len() as i64)?;
                out.int(self.peers.iter().filter(|p| p.4).count() as i64)?;
                out.end()
            }
            "espnow_stats" => {
                out.begin_tuple()?;
                for n in [3, 3, 1, 2, 0] {
                    out.int(n)?;
                }
                out.end()
            }
            _ => Err(Error::UnknownIdentifier),
        }
    }

    fn functions(&self) -> &[HwFn] {
        FUNCTIONS
    }
}

struct Text(String);

impl Output for Text {
    fn write_str(&mut self, s: &str) {
        self.0.push_str(s);
    }
}

fn run(script: &str, radio: &mut MockRadio) -> String {
    let mut out = Text(String::new());
    let mut heap = vec![0u8; 32 * 1024];
    // network (11 functions) and espnow (8) together need more than the
    // interpreter's own 16 slots; the firmware has 96-128
    let mut slots = [None; 32];
    let mut vm = Interpreter::with_hardware(&mut out, radio)
        .with_heap(&mut heap)
        .with_frozen_modules(FROZEN)
        .with_func_slots(&mut slots);
    if let Err(err) = vm.eval(script) {
        let mut message = Text(String::new());
        vm.write_exception(err, &mut message);
        panic!("{} at line {:?}", message.0, vm.error_line());
    }
    let _ = vm; // ends the borrow of `out`
    out.0
}

#[test]
fn send_and_receive_like_micropython() {
    let mut radio = MockRadio {
        incoming: VecDeque::from([(0, &b"first"[..]), (250, &b"later"[..])]),
        ..Default::default()
    };
    let out = run(
        "import network, espnow\n\
         e = espnow.ESPNow()\n\
         try:\n    e.active(True)\nexcept OSError:\n    print('no WLAN: OSError')\n\
         sta = network.WLAN(network.STA_IF)\n\
         sta.active(True)\n\
         print(e.active(), e.active(True), e.active())\n\
         peer = b'\\x24\\x0a\\xc4\\x12\\x34\\x56'\n\
         try:\n    e.send(peer, 'x')\nexcept OSError:\n    print('not a peer: OSError')\n\
         e.add_peer(peer)\n\
         print(e.send(peer, 'hello'), e.send(peer, b'raw', False), e.any())\n\
         print(e.recv())\n\
         print(e.peers_table)\n\
         print(e.recv(0), e.any())\n\
         t = ticks_ms()\n\
         print(e.recv(100), ticks_ms() - t)\n\
         print(e.irecv(), ticks_ms() - t)\n\
         print(espnow.MAX_DATA_LEN, e.config('timeout_ms'))\n\
         e.config(timeout_ms=20, rxbuf=1024)\n\
         t = ticks_ms()\n\
         print(e.recv(), ticks_ms() - t, e.config('rxbuf'))\n\
         e.config(rate=11)\n\
         try:\n    e.config(rate=4)\nexcept ValueError:\n    print('rate 4: ValueError')\n\
         try:\n    e.config('rate')\nexcept ValueError:\n    print('rate: write-only')\n\
         print(e.stats())\n\
         print(e.active(False), e.peers_table)\n",
        &mut radio,
    );
    assert_eq!(
        out,
        "no WLAN: OSError\n\
         False True True\n\
         not a peer: OSError\n\
         True True True\n\
         [b'$\\n\\xc4\\x124V', b'first']\n\
         {b'$\\n\\xc4\\x124V': [-52, 0]}\n\
         [None, None] False\n\
         [None, None] 100\n\
         [b'$\\n\\xc4\\x124V', b'later'] 250\n\
         250 300000\n\
         [None, None] 20 1024\n\
         rate 4: ValueError\n\
         rate: write-only\n\
         (3, 3, 1, 2, 0)\n\
         False {}\n"
    );
    assert!(
        radio.log.contains(
            "espnow_add_peer([24, 0a, c4, 12, 34, 56],[],0,0,0)\n\
             espnow_send([24, 0a, c4, 12, 34, 56],\"hello\",1)\n\
             espnow_send([24, 0a, c4, 12, 34, 56],[72, 61, 77],0)\n"
        ) && radio.log.contains("espnow_rate(11)\n"),
        "{}",
        radio.log
    );
}

#[test]
fn peers_like_micropython() {
    let mut radio = MockRadio {
        wlan: true,
        ..Default::default()
    };
    let out = run(
        "import espnow\n\
         e = espnow.ESPNow()\n\
         e.active(True)\n\
         a = b'\\x02\\x00\\x00\\x00\\x00\\x01'\n\
         b = b'\\x02\\x00\\x00\\x00\\x00\\x02'\n\
         bcast = b'\\xff' * 6\n\
         e.set_pmk(b'0123456789abcdef')\n\
         e.add_peer(a)\n\
         e.add_peer(b, b'fedcba9876543210', 6)\n\
         e.add_peer(bcast)\n\
         print(e.peer_count(), len(e.get_peers()))\n\
         print(e.get_peer(b))\n\
         e.mod_peer(b, channel=11, ifidx=1)\n\
         print(e.get_peer(b))\n\
         print(e.send(bcast, 'all'), e.send('to every peer'))\n\
         e.del_peer(a)\n\
         try:\n    e.get_peer(a)\nexcept OSError:\n    print('deleted: OSError')\n\
         print(e.peer_count())\n",
        &mut radio,
    );
    assert_eq!(
        out,
        "(3, 1) 2\n\
         (b'\\x02\\x00\\x00\\x00\\x00\\x02', b'fedcba9876543210', 6, 0, True)\n\
         (b'\\x02\\x00\\x00\\x00\\x00\\x02', b'\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00\\x00', 11, 1, False)\n\
         True False\n\
         deleted: OSError\n\
         (2, 0)\n"
    );
    // send(msg) went to each unicast peer (neither acknowledged: False)
    assert!(
        radio.log.contains(
            "espnow_send([02, 00, 00, 00, 00, 01],\"to every peer\",1)\n\
             espnow_send([02, 00, 00, 00, 00, 02],\"to every peer\",1)\n"
        ),
        "{}",
        radio.log
    );
}

#[test]
fn station_channel_for_espnow() {
    let mut radio = MockRadio {
        channel: 1,
        ..Default::default()
    };
    let out = run(
        "import network\n\
         sta = network.WLAN(network.STA_IF)\n\
         sta.active(True)\n\
         print(sta.config('channel'))\n\
         sta.config(channel=6)\n\
         print(sta.config('channel'))\n",
        &mut radio,
    );
    assert_eq!(out, "1\n6\n");
    assert!(radio.log.contains("wifi_channel(6)\n"), "{}", radio.log);
}

#[test]
fn long_range_protocol_for_espnow() {
    let mut radio = MockRadio::default();
    let out = run(
        "import network, espnow\n\
         sta = network.WLAN(network.STA_IF)\n\
         sta.active(True)\n\
         e = espnow.ESPNow()\n\
         e.active(True)\n\
         print(sta.config('protocol'))\n\
         try:\n    e.config(rate=41)\nexcept OSError:\n    print('LR rate without MODE_LR: OSError')\n\
         sta.config(protocol=network.MODE_11B | network.MODE_11G | network.MODE_11N | network.MODE_LR)\n\
         print(sta.config('protocol'))\n\
         e.config(rate=41)\n\
         sta.config(protocol=network.MODE_LR)\n\
         print(sta.config('protocol'))\n\
         try:\n    sta.config(protocol=network.MODE_11G)\nexcept ValueError:\n    print('11g alone: ValueError')\n",
        &mut radio,
    );
    assert_eq!(
        out,
        "7\n\
         LR rate without MODE_LR: OSError\n\
         15\n\
         8\n\
         11g alone: ValueError\n"
    );
    assert!(
        radio
            .log
            .contains("wifi_protocol(15)\nwifi_protocol()\nespnow_rate(41)\n"),
        "{}",
        radio.log
    );
}
