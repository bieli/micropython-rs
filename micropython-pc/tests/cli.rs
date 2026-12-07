//! `mpy-cli` as a user runs it: a script file, its arguments, stdin, the
//! exit status, Ctrl-C, a closed pipe, the REPL.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_mpy-cli");

/// A script in the temporary folder (a name per test: they run in parallel).
fn script(name: &str, source: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("mpy-cli-test-{}-{name}.py", std::process::id()));
    std::fs::write(&path, source).unwrap();
    path
}

/// Runs a script with arguments and stdin.
fn run(name: &str, source: &str, args: &[&str], stdin: &str) -> Output {
    let path = script(name, source);
    let mut child = Command::new(BIN)
        .arg(&path)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let _ = std::fs::remove_file(path);
    output
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

#[test]
fn sys_argv_platform_and_exit_status() {
    let out = run(
        "sys",
        "import sys\nprint(sys.platform, sys.argv[1:], len(sys.argv))\nsys.exit(3)\n",
        &["-v", "data.txt"],
        "",
    );
    let platform = if cfg!(target_os = "macos") {
        "darwin"
    } else if cfg!(windows) {
        "win32"
    } else {
        std::env::consts::OS
    };
    assert_eq!(
        text(&out.stdout),
        format!("{platform} ['-v', 'data.txt'] 3\n")
    );
    assert_eq!(out.status.code(), Some(3));

    let out = run("exitmsg", "import sys\nsys.exit('bad input')\n", &[], "");
    assert_eq!(text(&out.stderr), "bad input\n");
    assert_eq!(out.status.code(), Some(1));
    let out = run(
        "exit0",
        "import sys\nsys.exit()\nprint('not here')\n",
        &[],
        "",
    );
    assert_eq!(
        (text(&out.stdout), out.status.code()),
        (String::new(), Some(0))
    );
}

#[test]
fn uncaught_exception_goes_to_stderr() {
    let out = run(
        "raise",
        "print('before')\nraise ValueError('bad')\n",
        &[],
        "",
    );
    assert_eq!(text(&out.stdout), "before\n");
    let err = text(&out.stderr);
    assert!(
        err.starts_with("Traceback (most recent call last):\n"),
        "{err}"
    );
    assert!(
        err.contains(", line 2, in <module>\nValueError: bad"),
        "{err}"
    );
    assert_eq!(out.status.code(), Some(1));
    let missing = Command::new(BIN).arg("no-such-script.py").output().unwrap();
    assert_eq!(missing.status.code(), Some(2));
    assert!(text(&missing.stderr).contains("can't open file"));
}

#[test]
fn time_on_the_pc_clock() {
    let out = run(
        "time",
        "import time\n\
         print(time.gmtime(0))\n\
         print(time.gmtime(1700000000))\n\
         print(time.mktime(time.localtime(1700000000)))\n\
         t = time.time()\n\
         print(type(t), t > 1.7e9)\n\
         start = time.ticks_ms()\n\
         time.sleep(0.05)\n\
         time.sleep_ms(20)\n\
         print(time.ticks_diff(time.ticks_ms(), start) >= 70)\n",
        &[],
        "",
    );
    assert_eq!(
        text(&out.stdout),
        "(1970, 1, 1, 0, 0, 0, 3, 1)\n\
         (2023, 11, 14, 22, 13, 20, 1, 318)\n\
         1700000000\n\
         <class 'float'> True\n\
         True\n",
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn input_reads_lines_then_eof_error() {
    let out = run(
        "input",
        "name = input('name? ')\nprint('hi', name)\nprint(input())\n\
         try:\n    input()\nexcept EOFError as e:\n    print('EOFError:', e)\n",
        &[],
        "Ada\r\nsecond\n",
    );
    assert_eq!(
        text(&out.stdout),
        "name? hi Ada\nsecond\nEOFError: EOF when reading a line\n"
    );
}

#[test]
fn windows_and_old_mac_line_endings() {
    let out = run("crlf", "s = '''a\r\nb'''\r\nprint(len(s))\r\n", &[], "");
    assert_eq!(text(&out.stdout), "3\n");
    let out = run("cr", "print(1)\rprint(2)\r", &[], "");
    assert_eq!(text(&out.stdout), "1\n2\n");
}

#[test]
fn repl_shares_stdin_with_input() {
    let mut child = Command::new(BIN)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"x = input()\nhello\nprint(x * 2)\nimport sys\nprint(sys.argv)\n")
        .unwrap();
    let out = text(&child.wait_with_output().unwrap().stdout);
    assert!(out.contains("hellohello\n"), "{out}");
    assert!(out.contains("['']\n"), "{out}");
}

/// `mpy-cli x.py | head -1`: no panic, the SIGPIPE status.
#[cfg(unix)]
#[test]
fn closed_pipe_ends_quietly() {
    use std::io::{BufRead, BufReader};
    let path = script("pipe", "i = 0\nwhile True:\n    print(i)\n    i += 1\n");
    let mut child = Command::new(BIN)
        .arg(&path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut first = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut first)
        .unwrap();
    assert_eq!(first, "0\n");
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_file(path);
    assert_eq!(out.status.code(), Some(141));
    assert_eq!(text(&out.stderr), "");
}

/// Ctrl-C (SIGINT) stops a sleep and a busy loop: `KeyboardInterrupt`, 130.
#[cfg(unix)]
#[test]
fn ctrl_c_raises_keyboard_interrupt() {
    use std::io::{BufRead, BufReader};
    for (name, source) in [
        ("sleep", "import time\nprint('go')\ntime.sleep(30)\n"),
        ("busy", "print('go')\nwhile True:\n    pass\n"),
    ] {
        let path = script(name, source);
        let mut child = Command::new(BIN)
            .arg(&path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Once it printed, its Ctrl-C handler is set
        let mut line = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        stdout.read_line(&mut line).unwrap();
        let started = std::time::Instant::now();
        let kill = Command::new("kill")
            .args(["-INT", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(kill.success());
        let out = child.wait_with_output().unwrap();
        let _ = std::fs::remove_file(path);
        assert!(started.elapsed().as_secs() < 5, "{name}: too slow");
        assert_eq!(out.status.code(), Some(130), "{name}");
        assert!(
            text(&out.stderr).ends_with("KeyboardInterrupt\n"),
            "{name}: {}",
            text(&out.stderr)
        );
    }
}

/// An empty folder of its own, in the temporary folder.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("mpy-cli-root-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run_in(dir: &PathBuf, options: &[&str], source: &str) -> Output {
    std::fs::write(dir.join("main.py"), source).unwrap();
    Command::new(BIN)
        .current_dir(dir)
        .args(options)
        .arg("main.py")
        .output()
        .unwrap()
}

/// `open()`, `os` and `import` work on the folder's files, with the boards'
/// names: nothing outside the folder, no subfolders.
#[test]
fn files_are_the_folders() {
    let dir = folder("files");
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("has space.txt"), "x").unwrap();
    std::fs::write(dir.join("greet.py"), "def hi(n):\n    return 'hi ' + n\n").unwrap();
    let out = run_in(
        &dir,
        &[],
        "import os, greet\n\
         print(greet.hi('pc'))\n\
         print(sorted(os.listdir()))\n\
         with open('data.txt', 'w') as f:\n    f.write('line 1\\n')\n\
         with open('data.txt', 'a') as f:\n    f.write('line 2\\n')\n\
         print(open('data.txt').read().split('\\n'), os.stat('data.txt')[6])\n\
         os.rename('data.txt', 'kept.txt')\n\
         f = open('unclosed.txt', 'w')\n\
         f.write('saved anyway')\n\
         for bad in ('sub/x.txt', '../escape.txt', 'has space.txt', 'sub'):\n\
         \x20   try:\n\
         \x20       open(bad)\n\
         \x20   except OSError as e:\n\
         \x20       print(bad, e.args[0])\n\
         os.remove('greet.py')\n\
         print(sorted(os.listdir()))\n",
    );
    assert_eq!(
        text(&out.stdout),
        "hi pc\n\
         ['greet.py', 'main.py']\n\
         ['line 1', 'line 2', ''] 14\n\
         sub/x.txt 22\n\
         ../escape.txt 22\n\
         has space.txt 22\n\
         sub 2\n\
         ['kept.txt', 'main.py', 'unclosed.txt']\n",
        "{}",
        text(&out.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("kept.txt")).unwrap(),
        "line 1\nline 2\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("unclosed.txt")).unwrap(),
        "saved anyway"
    );
    assert!(!dir.parent().unwrap().join("escape.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// `--root DIR` and `--ram` choose the files; a bad root is an error.
#[test]
fn root_and_ram_options() {
    let dir = folder("options");
    let data = folder("options-data");
    std::fs::write(data.join("in.txt"), "from the root").unwrap();
    let root = data.to_str().unwrap();
    let out = run_in(
        &dir,
        &["--root", root],
        "print(open('in.txt').read())\nopen('out.txt', 'w').write('x')\n",
    );
    assert_eq!(
        text(&out.stdout),
        "from the root\n",
        "{}",
        text(&out.stderr)
    );
    assert!(data.join("out.txt").exists());
    // In RAM: the folder's files aren't there, and nothing is left behind
    let out = run_in(
        &dir,
        &["--ram"],
        "import os\nprint(os.listdir())\nwith open('ram.txt', 'w') as f:\n    f.write('x')\nprint(os.listdir())\n",
    );
    assert_eq!(text(&out.stdout), "[]\n['ram.txt']\n");
    assert!(!dir.join("ram.txt").exists());
    let out = run_in(&dir, &["--root", "no-such-folder"], "print(1)\n");
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("--root no-such-folder"));
    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(data);
}

/// The `host` level on a big stack: CPython's recursion depth, and
/// `RecursionError` (not a crash) beyond it, however deep.
#[test]
fn deep_recursion_as_cpython() {
    let out = run(
        "recursion",
        "def f(n):\n    return 0 if n == 0 else 1 + f(n - 1)\n\
         print(f(990))\n\
         try:\n    f(100000)\nexcept RecursionError:\n    print('RecursionError')\n\
         def g():\n    return g()\n\
         try:\n    g()\nexcept RecursionError:\n    print('endless: RecursionError')\n",
        &[],
        "",
    );
    assert_eq!(
        text(&out.stdout),
        "990\nRecursionError\nendless: RecursionError\n",
        "{}",
        text(&out.stderr)
    );
}

/// A 64 MB heap by default; a full heap is a quick `MemoryError` (a list
/// growing into the last free bytes once took a collection per `append`).
#[test]
fn big_heap_and_quick_memory_error() {
    let out = run(
        "bigheap",
        "x = list(range(1000000))\nprint(len(x), sum(x))\n",
        &[],
        "",
    );
    assert_eq!(text(&out.stdout), "1000000 499999500000\n");
    let path = script(
        "full",
        "l = []\ntry:\n    while True:\n        l.append(len(l))\n\
         except MemoryError:\n    print('MemoryError', len(l) > 50000)\n",
    );
    let started = std::time::Instant::now();
    let out = Command::new(BIN)
        .args(["--heap", "1"])
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(path);
    assert_eq!(
        text(&out.stdout),
        "MemoryError True\n",
        "{}",
        text(&out.stderr)
    );
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    let bad = Command::new(BIN)
        .args(["--heap", "0", "x.py"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn network_module_without_a_scan() {
    // The scan itself needs a Wi-Fi card (tried by hand: src/wifi.rs); the
    // rest is the boards' API
    let out = run(
        "network",
        "import network\n\
         w = network.WLAN(network.STA_IF)\n\
         print(w.active(), network.AUTH_WPA2_PSK, w.SEC_WPA3)\n\
         try:\n    w.scan()\nexcept OSError as e:\n    print('OSError', e)\n\
         print(w.active(True), w.active())\n\
         try:\n    network.WLAN(network.AP_IF)\nexcept ValueError as e:\n    print('ValueError', e)\n\
         print(callable(w.scan))\n",
        &[],
        "",
    );
    assert_eq!(
        text(&out.stdout),
        "False 3 6\n\
         OSError Wi-Fi is off: call active(True) first\n\
         True True\n\
         ValueError a PC has only the station (network.STA_IF)\n\
         True\n",
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn simulated_analog_inputs() {
    // The TTGO's inputs at their defaults (`src/analog.rs`): a sine around
    // 1650 mV on GPIO36, 1200 mV on GPIO39, a 3.95 V battery. No window
    // (it would hold the inputs' controls, and stay up after the script:
    // where a window can open, as on macOS, the test would wait for ever)
    let path = script(
        "analog",
        "from machine import ADC, Pin\n\
         a = ADC(Pin(39))\n\
         print(1150 < adc_mv(39) < 1250, 1150 < a.read_uv() // 1000 < 1250)\n\
         print(0 < a.read() < 4095, 0 < a.read_u16() < 65535)\n\
         print(400 <= adc_mv(36, 4) <= 2900, 3900 < battery_mv() < 4000, adc_vref())\n\
         try:\n    ADC(Pin(35))\nexcept ValueError:\n    print('ValueError pin 35')\n\
         try:\n    adc_mv(36, 0)\nexcept ValueError:\n    print('ValueError 0 samples')\n\
         try:\n    ADC(36, atten=0)\nexcept ValueError as e:\n    print('ValueError', e)\n",
    );
    let out = Command::new(BIN)
        .arg("--no-window")
        .arg(&path)
        .output()
        .unwrap();
    let _ = std::fs::remove_file(path);
    assert_eq!(
        text(&out.stdout),
        "True True\n\
         True True\n\
         True True 1100\n\
         ValueError pin 35\n\
         ValueError 0 samples\n\
         ValueError only ADC.ATTN_11DB (0-3.3 V)\n",
        "{}",
        text(&out.stderr)
    );
}
