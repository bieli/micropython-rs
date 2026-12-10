//! `mpy-cli` as a user runs it: a script file, its arguments, stdin, the
//! exit status, Ctrl-C, a closed pipe, the REPL.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_mpy-cli");

/// How long a test's `mpy-cli` may run: one that hangs is killed, and the
/// test fails with what it printed (not a CI job that waits for hours).
const LIMIT: Duration = Duration::from_secs(120);

/// `child.wait_with_output()`, within `LIMIT`.
fn finish(mut child: Child) -> Output {
    fn drain<R: Read + Send + 'static>(pipe: Option<R>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut data = Vec::new();
            if let Some(mut pipe) = pipe {
                let _ = pipe.read_to_end(&mut data);
            }
            data
        })
    }
    drop(child.stdin.take()); // (its end of the input)
    let (stdout, stderr) = (drain(child.stdout.take()), drain(child.stderr.take()));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if started.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            panic!(
                "mpy-cli still ran after {} s: killed\nstdout:\n{}\nstderr:\n{}",
                LIMIT.as_secs(),
                text(&stdout.join().unwrap()),
                text(&stderr.join().unwrap())
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    Output {
        status,
        stdout: stdout.join().unwrap(),
        stderr: stderr.join().unwrap(),
    }
}

/// `command.output()`, within `LIMIT`.
fn output(command: &mut Command) -> Output {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    finish(child)
}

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
    let output = finish(child);
    let _ = std::fs::remove_file(path);
    output
}

/// Runs a script with `mpy-cli`'s options (before the script) and no stdin.
fn run_with(options: &[&str], name: &str, source: &str) -> Output {
    let path = script(name, source);
    let out = output(Command::new(BIN).args(options).arg(&path));
    let _ = std::fs::remove_file(path);
    out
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
    let missing = output(Command::new(BIN).arg("no-such-script.py"));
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

/// `sys.stdin` reads the same bytes as `input()`; at the end of the input
/// its reads give what is left, then '', and `select` sees it readable.
#[test]
fn sys_stdin_and_select() {
    let out = run(
        "stdin",
        "import sys, select\nprint(input())\n\
         print(repr(sys.stdin.read(3)), repr(sys.stdin.readline()))\n\
         p = select.poll()\np.register(sys.stdin, select.POLLIN)\nprint(len(p.poll(1000)))\n\
         print(repr(sys.stdin.read()))\n\
         print(repr(sys.stdin.readline()), repr(sys.stdin.read(2)), len(p.poll(0)))\n",
        &[],
        "first\nabcdef\r\nza\u{17c}\u{f3}\u{142}\u{107}\nend",
    );
    assert_eq!(
        text(&out.stdout),
        "first\n'abc' 'def\\n'\n1\n'za\u{17c}\u{f3}\u{142}\u{107}\\nend'\n'' '' 1\n"
    );
}

/// At the REPL (Thonny's raw REPL), a script reads what is sent after it.
#[test]
fn repl_script_reads_sys_stdin() {
    let mut child = Command::new(BIN)
        .arg("--repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"\x01import sys\nprint(repr(sys.stdin.read(3)), repr(sys.stdin.readline()))\n\x04abcde\r\n")
        .unwrap();
    let out = text(&finish(child).stdout);
    assert!(out.contains("OK'abc' 'de\\n'\n"), "{out}");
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
    let out = text(&finish(child).stdout);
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
    let out = finish(child);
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
        let out = finish(child);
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
    output(
        Command::new(BIN)
            .current_dir(dir)
            .args(options)
            .arg("main.py"),
    )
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
         for name in ('sub/x.txt', '../escape.txt', 'has space.txt', 'sub'):\n\
         \x20   try:\n\
         \x20       print(name, open(name).read())\n\
         \x20   except OSError as e:\n\
         \x20       print(name, e.args[0])\n\
         open('../../escape.txt', 'w').write('in the folder')\n\
         os.remove('greet.py')\n\
         print(sorted(os.listdir()))\n",
    );
    assert_eq!(
        text(&out.stdout),
        "hi pc\n\
         ['greet.py', 'has space.txt', 'main.py', 'sub']\n\
         ['line 1', 'line 2', ''] 14\n\
         sub/x.txt 2\n\
         ../escape.txt 2\n\
         has space.txt x\n\
         sub 21\n\
         ['escape.txt', 'has space.txt', 'kept.txt', 'main.py', 'sub', 'unclosed.txt']\n",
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
    // `..` stops at the folder: the script's `/`
    assert!(!dir.parent().unwrap().join("escape.txt").exists());
    assert!(dir.join("escape.txt").exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// Subfolders: `mkdir`, `chdir`, `getcwd`, paths, `import` from the
/// current folder, a file opened before a `chdir`, the errors.
#[test]
fn folders() {
    let dir = folder("folders");
    let out = run_in(
        &dir,
        &[],
        "import os\n\
         print(repr(os.getcwd()))\n\
         os.mkdir('lib')\n\
         open('lib/helper.py', 'w').write('def hi():\\n    return 42\\n')\n\
         open('notes.txt', 'w').write('one\\ntwo\\n')\n\
         print(os.listdir(), os.listdir('lib'), os.ilistdir('/')[0][:2])\n\
         print(os.stat('lib')[0], os.stat('notes.txt')[0], os.stat('notes.txt')[6], os.size('lib'))\n\
         f = open('notes.txt')\n\
         os.chdir('lib')\n\
         import helper\n\
         print(os.getcwd(), os.listdir(), helper.hi(), f.readline().strip())\n\
         os.chdir('..')\n\
         os.mkdir('lib/sub')\n\
         os.rename('notes.txt', 'lib/sub/n.txt')\n\
         print(open('/lib/sub/n.txt').read().split())\n\
         for f in (lambda: os.mkdir('lib'), lambda: os.rmdir('lib'), lambda: os.remove('lib'),\n\
         \x20         lambda: open('lib'), lambda: os.chdir('lib/helper.py'), lambda: os.chdir('no'),\n\
         \x20         lambda: open('a:b', 'w')):\n\
         \x20   try:\n\
         \x20       f()\n\
         \x20   except OSError as e:\n\
         \x20       print(e.errno, end=' ')\n\
         print()\n",
    );
    assert_eq!(
        text(&out.stdout),
        "'/'\n\
         ['lib', 'main.py', 'notes.txt'] ['helper.py'] ('lib', 16384)\n\
         16384 32768 8 0\n\
         /lib ['helper.py'] 42 one\n\
         ['one', 'two']\n\
         17 39 21 21 20 2 22 \n",
        "{}",
        text(&out.stderr)
    );
    assert!(dir.join("lib/sub/n.txt").exists());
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
    let out = output(Command::new(BIN).args(["--heap", "1"]).arg(&path));
    let _ = std::fs::remove_file(path);
    assert_eq!(
        text(&out.stdout),
        "MemoryError True\n",
        "{}",
        text(&out.stderr)
    );
    assert!(started.elapsed().as_secs() < 30, "{:?}", started.elapsed());
    let bad = output(Command::new(BIN).args(["--heap", "0", "x.py"]));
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
    let out = output(Command::new(BIN).arg("--no-window").arg(&path));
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

#[test]
fn machine_devices_errors() {
    // What a PC without the device says (as OSError's errno, as MicroPython
    // has them), and the boards' classes that a PC's kernel replaces
    let out = run_with(
        &["--no-window"],
        "devices",
        "from machine import Pin, I2C, SoftI2C, SPI, UART, ADC\n\
         def tryit(f):\n    try:\n        f()\n        print('ok')\n    \
         except OSError as e:\n        print('OSError', e.errno)\n    \
         except ValueError as e:\n        print('ValueError')\n\
         tryit(lambda: I2C('/dev/i2c-mpy-none'))\n\
         tryit(lambda: SPI('/dev/spidev-mpy-none'))\n\
         tryit(lambda: Pin('mpy-no-such-line', Pin.IN))\n\
         tryit(lambda: UART('/dev/tty-mpy-none'))\n\
         tryit(lambda: UART(1))\n\
         tryit(lambda: SoftI2C(1, 2))\n\
         tryit(lambda: Pin(3, 9))\n\
         print(ADC(Pin(36)).read() > 0, repr(Pin('GPIO17')))\n",
    );
    // GPIO, I2C and SPI: Linux's device files, ENODEV elsewhere; serial
    // ports: Linux and macOS
    let (linux, unix) = (cfg!(target_os = "linux"), cfg!(unix));
    let expected = format!(
        "OSError {0}\nOSError {0}\nOSError {0}\nOSError {1}\nValueError\nValueError\nValueError\n\
         True Pin('GPIO17')\n",
        if linux { 2 } else { 19 },
        if unix { 2 } else { 19 },
    );
    assert_eq!(text(&out.stdout), expected, "{}", text(&out.stderr));
}

/// A serial port: a pseudo-terminal's, the test at the other end.
#[cfg(unix)]
#[test]
fn uart_over_a_pseudo_terminal() {
    use std::io::Read;
    use std::os::unix::io::FromRawFd;
    use std::time::{Duration, Instant};
    // SAFETY: a new pseudo-terminal, its name copied at once
    let (mut master, port) = unsafe {
        let fd = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(fd >= 0);
        assert_eq!(libc::grantpt(fd), 0);
        assert_eq!(libc::unlockpt(fd), 0);
        let name = std::ffi::CStr::from_ptr(libc::ptsname(fd))
            .to_string_lossy()
            .into_owned();
        libc::fcntl(fd, libc::F_SETFL, libc::O_NONBLOCK);
        (std::fs::File::from_raw_fd(fd), name)
    };
    // Held open, so the terminal lives until mpy-cli opens it
    let _keep = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&port)
        .unwrap();
    let path = script(
        "uart",
        &format!(
            "from machine import UART\n\
             u = UART('{port}', 115200, timeout=500)\n\
             print('wrote', u.write(b'ping\\n'))\n\
             print(u.readline())\n\
             print('any', u.any())\n\
             b = bytearray(3)\n\
             print(u.read(2), u.readinto(b), b)\n\
             u2 = UART('{port}', 9600)\n\
             print(u2.read() is None)\n\
             import sys\n\
             if sys.platform == 'linux':\n    \
             try:\n        UART('{port}', 12345)\n    except OSError as e:\n        print(e.errno)\n"
        ),
    );
    let child = Command::new(BIN)
        .arg("--no-window")
        .arg(&path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // What the script writes, then the answer
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got = Vec::new();
    while !got.ends_with(b"ping\n") && Instant::now() < deadline {
        let mut buf = [0u8; 64];
        match master.read(&mut buf) {
            Ok(n) => got.extend_from_slice(&buf[..n]),
            Err(_) => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    assert_eq!(got, b"ping\n");
    master.write_all(b"pong\nrest").unwrap();
    let out = finish(child);
    let _ = std::fs::remove_file(path);
    // Linux has standard rates only (macOS takes any)
    let odd_rate = if cfg!(target_os = "linux") {
        "22\n"
    } else {
        ""
    };
    let expected =
        format!("wrote 5\nb'pong\\n'\nany 4\nb're' 2 bytearray(b'st\\x00')\nTrue\n{odd_rate}");
    let stdout = text(&out.stdout);
    assert_eq!(stdout, expected, "{}", text(&out.stderr));
}

#[test]
fn sockets_and_json_on_localhost() {
    // A server and its client in one script (the OS completes the
    // connection before accept()), UDP both ways, the timeouts and errors
    // with MicroPython's errno numbers on every OS, json over the wire
    let out = run_with(
        &["--no-window"],
        "sockets",
        r#"import socket, json
srv = socket.socket()
srv.bind(('127.0.0.1', 0))
srv.listen(1)
port = srv.getsockname()[1]
print('port>0', port > 0)
c = socket.socket()
c.connect(('localhost', port))
conn, peer = srv.accept()
print('peer', peer[0])
c.send(b'hello\nworld')
print(conn.readline(), conn.recv(5))
conn.sendall(json.dumps({'ok': True}).encode())
print(json.loads(c.recv(100)))
c.send(b'abcdef')
buf = bytearray(4)
print(conn.readinto(buf), buf)
print(conn.readinto(buf, 2), buf)
c.send(memoryview(b'..xy')[2:])
print(conn.readinto(memoryview(buf)[2:]), buf)
c.send(b'0123')
print(conn.recv_into(buf, 3), buf, conn.recv(10))
conn.settimeout(0.2)
try:
    conn.recv(10)
except OSError as e:
    print('timeout', e.errno, e)
conn.setblocking(False)
try:
    conn.recv(10)
except OSError as e:
    print('nonblocking', e.errno)
c.close()
conn.setblocking(True)
print('closed', conn.recv(10))
conn.close(); srv.close()
try:
    socket.socket().connect(('127.0.0.1', port))
except OSError as e:
    print('refused', e.errno)
u1 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
u1.bind(('127.0.0.1', 0))
u2 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
u2.sendto(b'ping', u1.getsockname())
data, frm = u1.recvfrom(100)
print('udp', data, frm[0])
u1.sendto(b'pong', frm)
print('udp back', u2.recv(100))
u2.sendto(b'abc', u1.getsockname())
b2 = bytearray(5)
n, frm = u1.recvfrom_into(b2)
print('udp into', n, b2, frm[0])
print(socket.getaddrinfo('localhost', 80)[0][-1][1], len(socket.getaddrinfo('127.0.0.1', 80, socket.AF_INET)))
try:
    socket.getaddrinfo('no-such-host.invalid', 80)
except OSError as e:
    print('dns', e.errno)
"#,
    );
    assert_eq!(
        text(&out.stdout),
        "port>0 True\n\
         peer 127.0.0.1\n\
         b'hello\\n' b'world'\n\
         {'ok': True}\n\
         4 bytearray(b'abcd')\n\
         2 bytearray(b'efcd')\n\
         2 bytearray(b'efxy')\n\
         3 bytearray(b'012y') b'3'\n\
         timeout 110 [Errno 110] ETIMEDOUT: recv: timed out\n\
         nonblocking 11\n\
         closed b''\n\
         refused 111\n\
         udp b'ping' 127.0.0.1\n\
         udp back b'pong'\n\
         udp into 3 bytearray(b'abc\\x00\\x00') 127.0.0.1\n\
         80 1\n\
         dns -2\n",
        "{}",
        text(&out.stderr)
    );
}

/// One MQTT packet from `s`: its first byte and its body.
fn mqtt_packet(s: &mut std::net::TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut b = [0u8; 1];
    s.read_exact(&mut b).ok()?;
    let (mut n, mut shift) = (0usize, 0);
    loop {
        let mut c = [0u8; 1];
        s.read_exact(&mut c).ok()?;
        n |= ((c[0] & 127) as usize) << shift;
        if c[0] & 128 == 0 {
            break;
        }
        shift += 7;
    }
    let mut body = vec![0u8; n];
    s.read_exact(&mut body).ok()?;
    Some((b[0], body))
}

#[test]
fn umqtt_against_a_small_broker() {
    // The boards' MQTT client (micropython-esp32/modules/umqtt_simple.py,
    // `from umqtt.simple import ...`) against a broker of a few lines here:
    // CONNECT with a will, user and password; SUBSCRIBE (SUBACK, then a QoS 1
    // message the client acknowledges); a 200-byte QoS 0 publish echoed back
    // (a two-byte remaining length); QoS 1 (PUBACK); PINGREQ; check_msg()
    // with nothing there; DISCONNECT
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    let broker = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let mut log = Vec::new();
        while let Some((op, body)) = mqtt_packet(&mut s) {
            match op & 0xF0 {
                0x10 => {
                    log.push(format!(
                        "CONNECT flags {:#x} keepalive {} {:?}",
                        body[7],
                        body[9],
                        &body[10..]
                    ));
                    s.write_all(&[0x20, 2, 0, 0]).unwrap();
                }
                0x80 => {
                    log.push(format!("SUBSCRIBE {:?}", &body[2..]));
                    s.write_all(&[0x90, 3, body[0], body[1], 1]).unwrap();
                    // a QoS 1 message, packet id 7
                    s.write_all(&[0x32, 9, 0, 3, b'c', b'm', b'd', 0, 7, b'o', b'n'])
                        .unwrap();
                }
                0x40 => log.push(format!("PUBACK {:?}", body)),
                0x30 => {
                    let tlen = (body[0] as usize) << 8 | body[1] as usize;
                    let pid = if op & 6 != 0 { 2 } else { 0 };
                    log.push(format!(
                        "PUBLISH qos {} topic {:?} {} bytes",
                        (op >> 1) & 3,
                        String::from_utf8_lossy(&body[2..2 + tlen]),
                        body.len() - 2 - tlen - pid
                    ));
                    if op & 6 == 2 {
                        s.write_all(&[0x40, 2, body[2 + tlen], body[3 + tlen]])
                            .unwrap();
                    } else {
                        let mut echo =
                            vec![op, 0x80 | (body.len() & 127) as u8, (body.len() >> 7) as u8];
                        echo.extend_from_slice(&body);
                        s.write_all(&echo).unwrap();
                    }
                }
                0xC0 => {
                    log.push("PINGREQ".to_string());
                    s.write_all(&[0xD0, 0]).unwrap();
                }
                0xE0 => {
                    log.push("DISCONNECT".to_string());
                    break;
                }
                _ => log.push(format!("? {op:#x}")),
            }
        }
        log
    });
    let path = script(
        "umqtt",
        r#"import sys
from umqtt.simple import MQTTClient
got = []
def cb(t, m):
    got.append((t, len(m)))
c = MQTTClient('t1', '127.0.0.1', int(sys.argv[1]), user='u', password='p', keepalive=30)
c.set_last_will('w', 'bye')
print('connect', c.connect())
c.set_callback(cb)
print('nothing', c.check_msg())
c.subscribe('cmd/#', qos=1)
c.wait_msg()
c.publish('t/a', 'x' * 200)
c.wait_msg()
c.publish(b't/b', b'q1', qos=1)
c.ping()
print('ping', c.wait_msg())
print(got)
c.disconnect()
"#,
    );
    let out = output(Command::new(BIN).arg("--no-window").arg(&path).arg(&port));
    let _ = std::fs::remove_file(path);
    assert_eq!(
        text(&out.stdout),
        "connect 0\nnothing None\nping None\n[(b'cmd', 2), (b't/a', 200)]\n",
        "{}",
        text(&out.stderr)
    );
    let log = broker.join().unwrap();
    assert_eq!(
        log,
        [
            "CONNECT flags 0xc6 keepalive 30 [0, 2, 116, 49, 0, 1, 119, 0, 3, 98, 121, 101, 0, 1, 117, 0, 1, 112]",
            "SUBSCRIBE [0, 5, 99, 109, 100, 47, 35, 1]",
            "PUBACK [0, 7]",
            "PUBLISH qos 0 topic \"t/a\" 200 bytes",
            "PUBLISH qos 1 topic \"t/b\" 2 bytes",
            "PINGREQ",
            "DISCONNECT",
        ]
    );
}

#[test]
fn select_waits_for_sockets() {
    // select's poll objects and select(): a connection to accept, data to
    // read (and a line readline() kept), a closed peer, UDP, the timeouts
    let out = run_with(
        &["--no-window"],
        "select",
        r#"import socket, select, time
srv = socket.socket()
srv.bind(('127.0.0.1', 0))
srv.listen(2)
port = srv.getsockname()[1]
p = select.poll()
p.register(srv, select.POLLIN)
print('idle', p.poll(0))
t = time.ticks_ms()
print('wait', p.poll(50), time.ticks_diff(time.ticks_ms(), t) >= 45)
c = socket.socket()
c.connect(('127.0.0.1', port))
ev = p.poll(1000)
print('conn', len(ev), ev[0][0] is srv, ev[0][1])
conn, peer = srv.accept()
print('accepted', peer[0], p.poll(0))
p.register(conn, select.POLLIN)
print('nothing', p.poll(0))
c.send(b'hi')
ev = p.poll(1000)
print('data', [(o is conn, e) for o, e in ev], conn.recv(10))
p.modify(conn, select.POLLIN | select.POLLOUT)
print('out', [(o is conn, e) for o, e in p.poll(0)])
p.unregister(conn)
print('unreg', p.poll(0))
c.send(b'x')
r, w, x = select.select([conn, srv], [c], [], 1.0)
print('select', [o is conn for o in r], [o is c for o in w], x)
print(conn.recv(5))
r, w, x = select.select([conn], [], [], 0.05)
print('select timeout', r, w, x)
conn.send(b'line1\nline2\n')
time.sleep_ms(20)
print(c.readline())
print('buffered', select.select([c], [], [], 0)[0] == [c], c.readline())
c.close()
print('closed', select.select([conn], [], [], 1)[0] == [conn], conn.recv(5))
u1 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
u1.bind(('127.0.0.1', 0))
u2 = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
print('udp idle', select.select([u1], [], [], 0)[0])
u2.sendto(b'ping', u1.getsockname())
print('udp', select.select([u1], [u2], [], 1)[0] == [u1], u1.recv(10))
try:
    p.register(42, select.POLLIN)
except TypeError:
    print('TypeError')
import uselect
print(uselect.POLLIN, uselect.POLLOUT, uselect.POLLERR, uselect.POLLHUP)
"#,
    );
    assert_eq!(
        text(&out.stdout),
        "idle []\n\
         wait [] True\n\
         conn 1 True 1\n\
         accepted 127.0.0.1 []\n\
         nothing []\n\
         data [(True, 1)] b'hi'\n\
         out [(True, 4)]\n\
         unreg []\n\
         select [True] [True] []\n\
         b'x'\n\
         select timeout [] [] []\n\
         b'line1\\n'\n\
         buffered True b'line2\\n'\n\
         closed True b''\n\
         udp idle []\n\
         udp True b'ping'\n\
         TypeError\n\
         1 4 8 16\n",
        "{}",
        text(&out.stderr)
    );
}

/// Answers HTTP/1.0 requests on `stream` (TLS or plain): `/json` with the
/// request as JSON, `/slow` 300 ms late, `/abrupt` without TLS's goodbye
/// (`abrupt` is set: the caller drops the connection as it is), `/chunked`
/// in chunks, redirects (`/r301`, `/r303`, `/r307`, `/elsewhere`, `/loop`),
/// anything else with its request line.
fn answer(stream: &mut (impl Read + Write), abrupt: &mut bool) {
    let mut req = Vec::new();
    let mut byte = [0u8; 1];
    while !req.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => req.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&req).to_string();
    let mut words = head.split(' ');
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let header = |name: &str| {
        head.lines()
            .find_map(|l| l.strip_prefix(&format!("{name}: ")))
            .unwrap_or("")
            .to_string()
    };
    let mut body = vec![0u8; header("Content-Length").parse().unwrap_or(0)];
    let _ = stream.read_exact(&mut body);
    let (mut status, mut extra) = ("200 OK", String::new());
    let content = match path {
        "/slow" => {
            std::thread::sleep(Duration::from_millis(300));
            "late".to_string()
        }
        "/abrupt" => {
            *abrupt = true;
            "no close_notify".to_string()
        }
        "/chunked" => {
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\
                 7\r\nHello, \r\nA;x=y\r\nin chunks!\r\n0\r\n\r\n"
            );
            let _ = stream.flush();
            return;
        }
        // redirects: to an absolute path, a relative one, another port
        // (the plain server's, in `X-Port`), and for ever
        "/r301" | "/r303" | "/r307" | "/elsewhere" | "/loop" => {
            let (s, to) = match path {
                "/r301" => ("301 Moved Permanently", "/json?from=301".to_string()),
                "/r303" => ("303 See Other", "/json?from=303".to_string()),
                "/r307" => ("307 Temporary Redirect", "json?from=307".to_string()),
                "/elsewhere" => (
                    "302 Found",
                    format!("http://127.0.0.1:{}/json?from=302", header("X-Port")),
                ),
                _ => ("302 Found", "/loop".to_string()),
            };
            status = s;
            extra = format!("Location: {to}\r\n");
            "moved".to_string()
        }
        p if p.starts_with("/json") => format!(
            r#"{{"method": "{method}", "path": "{p}", "body": "{}", "x": "{}", "auth": "{}", "type": "{}"}}"#,
            String::from_utf8_lossy(&body).replace('"', "'"),
            header("X-A"),
            header("Authorization"),
            header("Content-Type")
        ),
        _ => head.lines().next().unwrap_or("").to_string(),
    };
    let _ = write!(
        stream,
        "HTTP/1.0 {status}\r\nContent-Type: text/plain\r\nX-Test: yes\r\n{extra}\r\n{content}"
    );
    let _ = stream.flush();
}

/// A TLS server on localhost with the test certificate (`tests/tls`), and a
/// plain HTTP one: their ports.
fn https_servers() -> (u16, u16) {
    use std::net::TcpListener;
    use std::sync::Arc;
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/tls");
    let cert =
        rustls::pki_types::CertificateDer::from(std::fs::read(dir.join("server.der")).unwrap());
    let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
        std::fs::read(dir.join("server.key.der")).unwrap().into(),
    );
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .unwrap(),
    );
    let tls = TcpListener::bind("127.0.0.1:0").unwrap();
    let plain = TcpListener::bind("127.0.0.1:0").unwrap();
    let ports = (
        tls.local_addr().unwrap().port(),
        plain.local_addr().unwrap().port(),
    );
    std::thread::spawn(move || {
        for tcp in tls.incoming().flatten() {
            let config = config.clone();
            std::thread::spawn(move || {
                let Ok(conn) = rustls::ServerConnection::new(config) else {
                    return;
                };
                let mut stream = rustls::StreamOwned::new(conn, tcp);
                let mut abrupt = false;
                answer(&mut stream, &mut abrupt);
                if !abrupt {
                    stream.conn.send_close_notify();
                    let _ = stream.flush();
                }
            });
        }
    });
    std::thread::spawn(move || {
        for mut tcp in plain.incoming().flatten() {
            std::thread::spawn(move || answer(&mut tcp, &mut false));
        }
    });
    ports
}

/// `ssl` and `urequests` against the local servers: certificates not
/// checked and checked (the test CA as `cadata`; refused without it, or for
/// another name), `SSLContext`, `select` and timeouts on a TLS socket, a
/// server that ends without TLS's goodbye, http:// and https:// requests.
#[test]
fn ssl_and_urequests_on_localhost() {
    let (tls, plain) = https_servers();
    let ca =
        std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/tls/ca.der")).unwrap();
    let ca_hex: String = ca.iter().map(|b| format!("{b:02x}")).collect();
    let path = script(
        "ssl",
        r#"import sys, ssl, socket, select, binascii, urequests, time
port, plain, ca = int(sys.argv[1]), int(sys.argv[2]), binascii.unhexlify(sys.argv[3])
def conn(**kw):
    s = socket.socket()
    s.settimeout(5)
    s.connect(('127.0.0.1', port))
    return ssl.wrap_socket(s, **kw)
s = conn(server_hostname='localhost')
s.write(b'GET /echo HTTP/1.0\r\n\r\n')
print('none', s.readline(), s.read())
s.close()
s = conn(server_hostname='localhost', cert_reqs=ssl.CERT_REQUIRED, cadata=ca)
print('required', len(s.getpeercert(True)) > 300)
s.close()
s = conn(cert_reqs=ssl.CERT_REQUIRED, cadata=ca)
print('by its IP')
s.close()
for kw in ({'server_hostname': 'localhost', 'cert_reqs': ssl.CERT_REQUIRED},
           {'server_hostname': 'example.com', 'cert_reqs': ssl.CERT_REQUIRED, 'cadata': ca}):
    try:
        conn(**kw)
        print('not refused')
    except OSError as e:
        print('refused', e.errno, 'UnknownIssuer' in e.args[1] or 'not valid for name' in e.args[1])
ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
ctx.verify_mode = ssl.CERT_REQUIRED
ctx.load_verify_locations(cadata=ca)
raw = socket.socket()
raw.connect(('127.0.0.1', port))
s = ctx.wrap_socket(raw, server_hostname='localhost')
raw.close()
s.write(b'GET /slow HTTP/1.0\r\n\r\n')
p = select.poll()
p.register(s, select.POLLIN)
print('slow', p.poll(0), len(p.poll(3000)), s.read())
s.close()
s = conn(server_hostname='localhost')
s.settimeout(0.05)
s.write(b'GET /slow HTTP/1.0\r\n\r\n')
try:
    s.recv(10)
except OSError as e:
    print('timeout', e.errno)
s.settimeout(5)
print(s.read().endswith(b'late'))
s.close()
r = urequests.get('https://localhost:%d/abrupt' % port)
print(r.status_code, r.headers['X-Test'], r.text)
r = urequests.post('https://127.0.0.1:%d/json' % port, json={'a': 1})
print(r.json())
r = urequests.get('http://127.0.0.1:%d/json?q=1' % plain, headers={'X-A': 'b'})
print(r.status_code, r.reason, r.json())
r = urequests.get('https://localhost:%d/r301' % port)
print(r.status_code, r.url == 'https://localhost:%d/json?from=301' % port, r.json()['path'])
r = urequests.post('http://127.0.0.1:%d/r303' % plain, data='x=1', headers={'Content-Type': 'text/plain'})
print(r.json()['method'], r.json()['body'], r.json()['type'])
r = urequests.put('http://127.0.0.1:%d/r307' % plain, json=[1], auth=('me', 'pw'))
print(r.json())
r = urequests.get('https://localhost:%d/elsewhere' % port, headers={'X-Port': str(plain)}, auth=('me', 'pw'))
print(r.url == 'http://127.0.0.1:%d/json?from=302' % plain, repr(r.json()['auth']))
r = urequests.get('http://127.0.0.1:%d/r301' % plain, allow_redirects=False)
print(r.status_code, r.reason, r.headers['Location'], r.text, r.ok)
try:
    urequests.get('http://127.0.0.1:%d/loop' % plain)
except OSError as e:
    print(e)
r = urequests.get('https://localhost:%d/chunked' % port)
print(r.text, r.headers['Transfer-Encoding'], r.raw)
r = urequests.get('http://127.0.0.1:%d/json' % plain, stream=True)
print(r.raw.read(9), r.content[-8:], r.raw)
h = {'X-A': 'kept'}
r = urequests.post('http://127.0.0.1:%d/json' % plain, json={}, headers=h)
print(h, r.json()['x'], r.ok)
try:
    ssl.wrap_socket(socket.socket())
except OSError as e:
    print('unconnected', e.errno)
try:
    ssl.wrap_socket(socket.socket(), server_side=True)
except ValueError:
    print('no servers')
"#,
    );
    let out = output(Command::new(BIN).arg("--no-window").arg(&path).args([
        tls.to_string(),
        plain.to_string(),
        ca_hex,
    ]));
    let _ = std::fs::remove_file(path);
    assert_eq!(
        text(&out.stdout),
        "none b'HTTP/1.0 200 OK\\r\\n' b'Content-Type: text/plain\\r\\nX-Test: yes\\r\\n\\r\\nGET /echo HTTP/1.0'\n\
         required True\n\
         by its IP\n\
         refused 5 True\n\
         refused 5 True\n\
         slow [] 1 b'HTTP/1.0 200 OK\\r\\nContent-Type: text/plain\\r\\nX-Test: yes\\r\\n\\r\\nlate'\n\
         timeout 110\n\
         True\n\
         200 yes no close_notify\n\
         {'method': 'POST', 'path': '/json', 'body': \"{'a': 1}\", 'x': '', 'auth': '', 'type': 'application/json'}\n\
         200 OK {'method': 'GET', 'path': '/json?q=1', 'body': '', 'x': 'b', 'auth': '', 'type': ''}\n\
         200 True /json?from=301\n\
         GET  \n\
         {'method': 'PUT', 'path': '/json?from=307', 'body': '[1]', 'x': '', 'auth': 'Basic bWU6cHc=', 'type': 'application/json'}\n\
         True ''\n\
         301 Moved Permanently /json?from=301 moved True\n\
         too many redirects\n\
         Hello, in chunks! chunked None\n\
         b'{\"method\"' b'pe\": \"\"}' None\n\
         {'X-A': 'kept'} kept True\n\
         unconnected 107\n\
         no servers\n",
        "stderr: {}",
        text(&out.stderr)
    );
}
