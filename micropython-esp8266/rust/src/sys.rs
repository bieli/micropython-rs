//! The SDK side's functions (sdk/main/main.c, sdk/main/hw.c), as safe Rust
//! functions. The C side checks pins and settings; its negative results
//! become errors here (`-1` ValueError, anything else below 0 OSError).

use micropython_rs::Error;

extern "C" {
    fn mp_write(data: *const u8, len: usize);
    fn mp_delay_ms(ms: u32);
    fn mp_ticks_us() -> i64;
    fn mp_restart() -> !;
    fn mp_free_heap() -> u32;
    fn mp_stack_low_water() -> u32;
    fn mp_cpu_mhz() -> u32;
    fn mp_led(on: i32);

    fn mp_pin_usable(pin: i32) -> i32;
    fn mp_pin_mode(pin: i32, mode: i32) -> i32;
    fn mp_pin_write(pin: i32, v: i32);
    fn mp_pin_read(pin: i32) -> i32;
    fn mp_pin_irq(pin: i32, trigger: i32) -> i32;
    fn mp_pin_irq_take() -> u32;
    fn mp_pin_irq_waiting() -> i32;
    fn mp_adc_read() -> i32;
    fn mp_pwm_set(pin: i32, freq: i32, duty_u16: i32) -> i32;
    fn mp_pwm_stop(pin: i32) -> i32;
    fn mp_i2c_init(sda: i32, scl: i32) -> i32;
    fn mp_i2c_xfer(addr: i32, w: *const u8, wlen: i32, r: *mut u8, rlen: i32) -> i32;
    fn mp_spi_init(sck: i32, mosi: i32, miso: i32, khz: i32, mode: i32) -> i32;
    fn mp_spi_xfer(tx: *const u8, rx: *mut u8, n: i32, fill: i32) -> i32;
    fn mp_uart1_init(baud: i32) -> i32;
    fn mp_uart1_write(data: *const u8, n: i32) -> i32;
    fn mp_wdt_enable(ms: u32);
    fn mp_wdt_feed();
    fn mp_wdt_disable();
    fn mp_reset_cause() -> i32;
    fn mp_reset_text() -> *const u8;
    fn mp_mac(out: *mut u8);
    fn mp_flash_size() -> u32;
    fn mp_hw_reset();
}

fn check(r: i32) -> Result<i32, Error> {
    match r {
        -1 => Err(Error::ValueError),
        r if r < 0 => Err(Error::IoError),
        r => Ok(r),
    }
}

/// A C `int` from a Python int: `ValueError` if it doesn't fit.
pub fn c_int(v: i64) -> Result<i32, Error> {
    i32::try_from(v).map_err(|_| Error::ValueError)
}

// SAFETY (all below): the C functions take plain values, or pointers with
// their lengths, and keep no pointer after they return

pub fn write(data: &[u8]) {
    unsafe { mp_write(data.as_ptr(), data.len()) }
}
pub fn delay_ms(ms: u32) {
    unsafe { mp_delay_ms(ms) }
}
pub fn ticks_us() -> u64 {
    unsafe { mp_ticks_us() as u64 }
}
pub fn restart() -> ! {
    unsafe { mp_restart() }
}
pub fn free_heap() -> u32 {
    unsafe { mp_free_heap() }
}
pub fn stack_low_water() -> u32 {
    unsafe { mp_stack_low_water() }
}
pub fn cpu_mhz() -> u32 {
    unsafe { mp_cpu_mhz() }
}
pub fn led(on: bool) {
    unsafe { mp_led(on as i32) }
}

/// A GPIO scripts may use (not the console's 1 and 3, not the flash's 6-11).
pub fn pin(v: i64) -> Result<i32, Error> {
    let p = c_int(v)?;
    if unsafe { mp_pin_usable(p) } == 0 {
        return Err(Error::ValueError);
    }
    Ok(p)
}
pub fn pin_mode(pin: i32, mode: i64) -> Result<(), Error> {
    check(unsafe { mp_pin_mode(pin, c_int(mode)?) }).map(|_| ())
}
pub fn pin_write(pin: i32, high: bool) {
    unsafe { mp_pin_write(pin, high as i32) }
}
pub fn pin_read(pin: i32) -> bool {
    unsafe { mp_pin_read(pin) != 0 }
}
pub fn pin_irq(pin: i32, trigger: i64) -> Result<(), Error> {
    check(unsafe { mp_pin_irq(pin, c_int(trigger)?) }).map(|_| ())
}
/// The pins whose interrupt fired since the last call (a bit per pin).
pub fn pin_irq_take() -> u32 {
    unsafe { mp_pin_irq_take() }
}
pub fn pin_irq_waiting() -> bool {
    unsafe { mp_pin_irq_waiting() != 0 }
}
/// A0's raw reading: 10 bits, 0-1023 for 0-1.0 V at the chip's TOUT pin.
pub fn adc_read() -> Result<u16, Error> {
    check(unsafe { mp_adc_read() }).map(|v| v as u16)
}
pub fn pwm_set(pin: i32, freq: i64, duty_u16: i64) -> Result<(), Error> {
    check(unsafe { mp_pwm_set(pin, c_int(freq)?, c_int(duty_u16)?) }).map(|_| ())
}
pub fn pwm_stop(pin: i32) -> Result<(), Error> {
    check(unsafe { mp_pwm_stop(pin) }).map(|_| ())
}
pub fn i2c_init(sda: i32, scl: i32) -> Result<(), Error> {
    check(unsafe { mp_i2c_init(sda, scl) }).map(|_| ())
}
/// Writes `w` (if not empty), then reads into `r` (if not empty), in one
/// transaction; neither: a probe. `OSError` when the device doesn't answer.
pub fn i2c_xfer(addr: u8, w: &[u8], r: &mut [u8]) -> Result<(), Error> {
    let (wlen, rlen) = (c_int(w.len() as i64)?, c_int(r.len() as i64)?);
    check(unsafe { mp_i2c_xfer(addr as i32, w.as_ptr(), wlen, r.as_mut_ptr(), rlen) }).map(|_| ())
}
pub fn spi_init(sck: i32, mosi: i32, miso: i32, khz: i64, mode: i64) -> Result<(), Error> {
    check(unsafe { mp_spi_init(sck, mosi, miso, c_int(khz)?, c_int(mode)?) }).map(|_| ())
}
/// Sends `tx` (or `fill` bytes, without `tx`) and keeps what came in in `rx`
/// (if any); `n` bytes.
pub fn spi_xfer(tx: Option<&[u8]>, rx: Option<&mut [u8]>, n: usize, fill: u8) -> Result<(), Error> {
    let tx = tx.map_or(core::ptr::null(), |t| t.as_ptr());
    let rx = rx.map_or(core::ptr::null_mut(), |r| r.as_mut_ptr());
    check(unsafe { mp_spi_xfer(tx, rx, c_int(n as i64)?, fill as i32) }).map(|_| ())
}
pub fn uart1_init(baud: i64) -> Result<(), Error> {
    check(unsafe { mp_uart1_init(c_int(baud)?) }).map(|_| ())
}
pub fn uart1_write(data: &[u8]) -> Result<usize, Error> {
    check(unsafe { mp_uart1_write(data.as_ptr(), c_int(data.len() as i64)?) }).map(|n| n as usize)
}
pub fn wdt_enable(ms: u32) {
    unsafe { mp_wdt_enable(ms) }
}
pub fn wdt_feed() {
    unsafe { mp_wdt_feed() }
}
pub fn wdt_disable() {
    unsafe { mp_wdt_disable() }
}
/// machine's PWRON_RESET 1, HARD_RESET 2, WDT_RESET 3, DEEPSLEEP_RESET 4,
/// SOFT_RESET 5.
pub fn reset_cause() -> i64 {
    unsafe { mp_reset_cause() as i64 }
}
pub fn reset_text() -> &'static str {
    // SAFETY: the C side returns one of its string literals
    let p = unsafe { mp_reset_text() };
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    core::str::from_utf8(unsafe { core::slice::from_raw_parts(p, len) }).unwrap_or("?")
}
pub fn mac() -> [u8; 6] {
    let mut m = [0u8; 6];
    unsafe { mp_mac(m.as_mut_ptr()) };
    m
}
pub fn flash_size() -> u32 {
    unsafe { mp_flash_size() }
}
/// A soft reset: pin interrupts, PWM, I2C and SPI from the last session
/// stop (not the watchdog, as in MicroPython).
pub fn hw_reset() {
    unsafe { mp_hw_reset() }
}
