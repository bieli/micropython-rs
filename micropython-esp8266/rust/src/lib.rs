//! micropython-rs on the ESP8266 (NodeMCU V3): a Rust library inside an
//! ESP8266_RTOS_SDK app (sdk/), which starts `rust_main` in a FreeRTOS task
//! and gives it the hardware through small C functions (sdk/main/main.c).
//!
//! Step 1: the blue LED (GPIO2, lit when low) flashes twice a second.
#![no_std]

extern "C" {
    fn mp_led(on: i32);
    fn mp_delay_ms(ms: u32);
    fn mp_write(data: *const u8, len: usize);
}

fn write(s: &str) {
    // SAFETY: the C side writes `len` bytes from `data` to the console
    unsafe { mp_write(s.as_ptr(), s.len()) }
}

#[no_mangle]
pub extern "C" fn rust_main() -> ! {
    write("micropython-rs on the ESP8266: Rust is running\n");
    loop {
        for _ in 0..2 {
            // SAFETY: plain C calls (a GPIO level, a FreeRTOS delay)
            unsafe {
                mp_led(1);
                mp_delay_ms(60);
                mp_led(0);
                mp_delay_ms(120);
            }
        }
        // SAFETY: as above
        unsafe { mp_delay_ms(640) };
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    write("*** panic\n");
    loop {}
}
