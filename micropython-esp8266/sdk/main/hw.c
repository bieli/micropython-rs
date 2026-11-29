// The ESP8266's peripherals for the Rust side (rust/src/board.rs), as small
// functions over the SDK's drivers: pins, pin interrupts, the ADC, PWM,
// I2C, SPI, UART1, the watchdog and the chip's facts. They return 0 (or a
// value) for success and a negative number for an error, which the Rust
// side turns into Python's exceptions.
//
// Pin numbers are GPIO numbers (NodeMCU's D0-D8 are 16, 5, 4, 0, 2, 14, 12,
// 13, 15). GPIO16 belongs to the RTC block: no pull-up, no open drain, no
// interrupt; GPIO0-15 have no pull-down.
#include <string.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/adc.h"
#include "driver/gpio.h"
#include "driver/i2c.h"
#include "driver/pwm.h"
#include "driver/uart.h"
#include "esp_attr.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_partition.h"
#include "spi_flash.h"
#include "rom/ets_sys.h"

// The modes, as the other boards number them (micropython-rs's machine.py)
#define MODE_OUT 1
#define MODE_IN 2
#define MODE_IN_PULLUP 3
#define MODE_IN_PULLDOWN 4
#define MODE_OUT_OD 5
#define MODE_OUT_OD_PULLUP 6

#define ERR_VALUE -1  // ValueError: a pin or a setting this chip hasn't
#define ERR_IO -2     // OSError: no answer on a bus, a driver error

// GPIO1 and GPIO3 are the console (UART0), GPIO6-11 the flash
static int usable(int pin) { return pin >= 0 && pin <= 16 && pin != 1 && pin != 3 && !(pin >= 6 && pin <= 11); }

int mp_pin_usable(int pin) { return usable(pin); }

int mp_pin_mode(int pin, int mode) {
    if (!usable(pin)) {
        return ERR_VALUE;
    }
    gpio_config_t c = {.pin_bit_mask = 1UL << pin, .intr_type = GPIO_INTR_DISABLE};
    switch (mode) {
    case MODE_OUT: c.mode = GPIO_MODE_OUTPUT; break;
    case MODE_IN: c.mode = GPIO_MODE_INPUT; break;
    case MODE_IN_PULLUP:
        if (pin == 16) return ERR_VALUE;
        c.mode = GPIO_MODE_INPUT;
        c.pull_up_en = GPIO_PULLUP_ENABLE;
        break;
    case MODE_IN_PULLDOWN:
        if (pin != 16) return ERR_VALUE;
        c.mode = GPIO_MODE_INPUT;
        c.pull_down_en = GPIO_PULLDOWN_ENABLE;
        break;
    case MODE_OUT_OD:
    case MODE_OUT_OD_PULLUP:
        if (pin == 16) return ERR_VALUE;
        c.mode = GPIO_MODE_OUTPUT_OD;
        c.pull_up_en = mode == MODE_OUT_OD_PULLUP ? GPIO_PULLUP_ENABLE : GPIO_PULLUP_DISABLE;
        break;
    default: return ERR_VALUE;
    }
    return gpio_config(&c) == ESP_OK ? 0 : ERR_VALUE;
}

void mp_pin_write(int pin, int v) { gpio_set_level(pin, v ? 1 : 0); }

int mp_pin_read(int pin) { return gpio_get_level(pin); }

// ---- pin interrupts: the ISR only records the pin --------------------------

static volatile uint32_t pending_pins;
static int isr_service;

// In IRAM: it runs while the flash (and its cache) is busy writing too
static void IRAM_ATTR pin_isr(void *arg) { pending_pins |= 1UL << (uint32_t)arg; }

// trigger: 1 rising, 2 falling, 3 both, 0 off
int mp_pin_irq(int pin, int trigger) {
    if (!usable(pin) || pin == 16 || trigger < 0 || trigger > 3) {
        return ERR_VALUE;
    }
    if (!isr_service) {
        if (gpio_install_isr_service(0) != ESP_OK) return ERR_IO;
        isr_service = 1;
    }
    gpio_isr_handler_remove(pin);
    gpio_set_intr_type(pin, GPIO_INTR_DISABLE);
    portENTER_CRITICAL();
    pending_pins &= ~(1UL << pin);
    portEXIT_CRITICAL();
    if (trigger == 0) {
        return 0;
    }
    gpio_isr_handler_add(pin, pin_isr, (void *)pin);
    gpio_set_intr_type(pin, trigger == 1 ? GPIO_INTR_POSEDGE : trigger == 2 ? GPIO_INTR_NEGEDGE : GPIO_INTR_ANYEDGE);
    return 0;
}

// The pins whose interrupt fired since the last call (a bit per pin)
uint32_t mp_pin_irq_take(void) {
    portENTER_CRITICAL();
    uint32_t p = pending_pins;
    pending_pins = 0;
    portEXIT_CRITICAL();
    return p;
}

// Whether a pin interrupt is waiting (not taking it)
int mp_pin_irq_waiting(void) { return pending_pins != 0; }

// Every pin interrupt off (a soft reset; the watchdog keeps running, as in
// MicroPython)
void mp_pin_irq_reset(void) {
    for (int pin = 0; pin < 16; pin++) {
        if (usable(pin) && isr_service) {
            gpio_set_intr_type(pin, GPIO_INTR_DISABLE);
            gpio_isr_handler_remove(pin);
        }
    }
    pending_pins = 0;
}

// ---- ADC: A0 (TOUT), 10 bits for 0-1.0 V at the chip ------------------------

static int adc_ready;

int mp_adc_read(void) {
    if (!adc_ready) {
        adc_config_t c = {.mode = ADC_READ_TOUT_MODE, .clk_div = 8};
        if (adc_init(&c) != ESP_OK) return ERR_IO;
        adc_ready = 1;
    }
    uint16_t v = 0;
    return adc_read(&v) == ESP_OK ? v : ERR_IO;
}

// ---- PWM: the SDK's (one period for all channels, up to 8 pins) -------------

#define PWM_MAX 8
static uint32_t pwm_pins[PWM_MAX];
static uint32_t pwm_duty[PWM_MAX];  // in microseconds of the period
static int pwm_count;
static uint32_t pwm_period;         // microseconds
static int pwm_running;

static int pwm_restart(void) {
    if (pwm_running) {
        pwm_stop(0);
        pwm_deinit();
        pwm_running = 0;
    }
    if (pwm_count == 0) {
        return 0;
    }
    if (pwm_init(pwm_period, pwm_duty, pwm_count, pwm_pins) != ESP_OK) return ERR_IO;
    if (pwm_start() != ESP_OK) return ERR_IO;
    pwm_running = 1;
    return 0;
}

// freq in Hz (10 Hz-50 kHz; one frequency for every PWM pin), duty 0-65535
int mp_pwm_set(int pin, int freq, int duty_u16) {
    if (!usable(pin) || pin == 16 || freq < 10 || freq > 50000 || duty_u16 < 0 || duty_u16 > 65535) {
        return ERR_VALUE;
    }
    uint32_t period = 1000000 / freq;
    int i, added = 0;
    for (i = 0; i < pwm_count && pwm_pins[i] != (uint32_t)pin; i++) {}
    if (i == pwm_count) {
        if (pwm_count == PWM_MAX) return ERR_VALUE;
        pwm_pins[pwm_count++] = pin;
        pwm_duty[i] = 0;
        mp_pin_mode(pin, MODE_OUT);
        added = 1;
    }
    // The period's duties scale with it
    if (period != pwm_period) {
        for (int k = 0; k < pwm_count; k++) {
            pwm_duty[k] = pwm_period ? (uint64_t)pwm_duty[k] * period / pwm_period : 0;
        }
    }
    pwm_duty[i] = (uint64_t)period * duty_u16 / 65535;
    // Only a duty changed: no restart (no glitch on the other pins)
    if (period == pwm_period && pwm_running && !added && pwm_set_duty(i, pwm_duty[i]) == ESP_OK) {
        return pwm_start() == ESP_OK ? 0 : ERR_IO;
    }
    pwm_period = period;
    return pwm_restart();
}

int mp_pwm_stop(int pin) {
    int i;
    for (i = 0; i < pwm_count && pwm_pins[i] != (uint32_t)pin; i++) {}
    if (i == pwm_count) {
        return 0;
    }
    pwm_count--;
    memmove(&pwm_pins[i], &pwm_pins[i + 1], (pwm_count - i) * sizeof pwm_pins[0]);
    memmove(&pwm_duty[i], &pwm_duty[i + 1], (pwm_count - i) * sizeof pwm_duty[0]);
    int r = pwm_restart();
    gpio_set_level(pin, 0);
    return r;
}

void mp_pwm_reset(void) {
    pwm_count = 0;
    pwm_restart();
}

// ---- I2C: the SDK's master (bit-banged; about 100 kHz at 160 MHz) -----------

static int i2c_ready;

int mp_i2c_init(int sda, int scl) {
    if (!usable(sda) || !usable(scl) || sda == 16 || scl == 16 || sda == scl) {
        return ERR_VALUE;
    }
    if (i2c_ready) {
        i2c_driver_delete(I2C_NUM_0);
        i2c_ready = 0;
    }
    i2c_config_t c = {
        .mode = I2C_MODE_MASTER,
        .sda_io_num = sda,
        .sda_pullup_en = GPIO_PULLUP_ENABLE,
        .scl_io_num = scl,
        .scl_pullup_en = GPIO_PULLUP_ENABLE,
        .clk_stretch_tick = 300,
    };
    if (i2c_driver_install(I2C_NUM_0, I2C_MODE_MASTER) != ESP_OK) return ERR_IO;
    if (i2c_param_config(I2C_NUM_0, &c) != ESP_OK) {
        i2c_driver_delete(I2C_NUM_0);
        return ERR_IO;
    }
    i2c_ready = 1;
    return 0;
}

// Writes wlen bytes (if any), then reads rlen (if any), as one transaction
// (a repeated start between them); a probe has neither
int mp_i2c_xfer(int addr, const uint8_t *w, int wlen, uint8_t *r, int rlen) {
    if (!i2c_ready) return ERR_IO;
    i2c_cmd_handle_t cmd = i2c_cmd_link_create();
    if (!cmd) return ERR_IO;
    i2c_master_start(cmd);
    if (wlen > 0 || rlen == 0) {
        i2c_master_write_byte(cmd, addr << 1 | I2C_MASTER_WRITE, true);
        if (wlen > 0) i2c_master_write(cmd, (uint8_t *)w, wlen, true);
    }
    if (rlen > 0) {
        if (wlen > 0) i2c_master_start(cmd);
        i2c_master_write_byte(cmd, addr << 1 | I2C_MASTER_READ, true);
        if (rlen > 1) i2c_master_read(cmd, r, rlen - 1, I2C_MASTER_ACK);
        i2c_master_read_byte(cmd, r + rlen - 1, I2C_MASTER_NACK);
    }
    i2c_master_stop(cmd);
    esp_err_t e = i2c_master_cmd_begin(I2C_NUM_0, cmd, 100 / portTICK_PERIOD_MS);
    i2c_cmd_link_delete(cmd);
    return e == ESP_OK ? 0 : ERR_IO;
}

void mp_i2c_reset(void) {
    if (i2c_ready) {
        i2c_driver_delete(I2C_NUM_0);
        i2c_ready = 0;
    }
}

// ---- SPI: in software on any pins (MicroPython's SoftSPI), mode 0-3 --------

static int spi_sck = -1, spi_mosi = -1, spi_miso = -1, spi_mode;
static uint32_t spi_half_us;

int mp_spi_init(int sck, int mosi, int miso, int khz, int mode) {
    if (!usable(sck) || !usable(mosi) || (miso != -1 && !usable(miso)) || khz < 1 || mode < 0 || mode > 3) {
        return ERR_VALUE;
    }
    spi_sck = sck, spi_mosi = mosi, spi_miso = miso, spi_mode = mode;
    spi_half_us = khz >= 500 ? 0 : 500 / khz;
    mp_pin_mode(sck, MODE_OUT);
    mp_pin_mode(mosi, MODE_OUT);
    if (miso != -1) mp_pin_mode(miso, MODE_IN);
    gpio_set_level(sck, mode >> 1);  // the idle level (polarity)
    return 0;
}

// Sends n bytes from tx (fill if tx is null), keeps what came in in rx (if
// not null)
int mp_spi_xfer(const uint8_t *tx, uint8_t *rx, int n, int fill) {
    if (spi_sck < 0) return ERR_IO;
    int pol = spi_mode >> 1, pha = spi_mode & 1;
    for (int i = 0; i < n; i++) {
        uint8_t out = tx ? tx[i] : fill, in = 0;
        for (int b = 7; b >= 0; b--) {
            if (!pha) gpio_set_level(spi_mosi, out >> b & 1);
            if (spi_half_us) ets_delay_us(spi_half_us);
            gpio_set_level(spi_sck, !pol);  // first edge
            if (pha) gpio_set_level(spi_mosi, out >> b & 1);
            else if (spi_miso >= 0) in = in << 1 | gpio_get_level(spi_miso);
            if (spi_half_us) ets_delay_us(spi_half_us);
            gpio_set_level(spi_sck, pol);  // second edge
            if (pha && spi_miso >= 0) in = in << 1 | gpio_get_level(spi_miso);
        }
        if (rx) rx[i] = in;
    }
    return 0;
}

void mp_spi_reset(void) { spi_sck = -1; }

// ---- UART1: transmit only, on GPIO2 (D4; the LED) --------------------------

static int uart1_ready;

int mp_uart1_init(int baud) {
    if (baud < 300 || baud > 4000000) return ERR_VALUE;
    uart_config_t c = {
        .baud_rate = baud,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
        .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
    };
    if (uart_param_config(UART_NUM_1, &c) != ESP_OK) return ERR_IO;
    if (!uart1_ready) {
        // (a TX buffer, as for UART0: see main.c)
        if (uart_driver_install(UART_NUM_1, 256, 512, 0, NULL, 0) != ESP_OK) return ERR_IO;
        uart1_ready = 1;
    }
    return 0;
}

int mp_uart1_write(const uint8_t *data, int n) {
    if (!uart1_ready) return ERR_IO;
    return uart_write_bytes(UART_NUM_1, (const char *)data, n);
}

// ---- the watchdog: a script's deadline, checked by the reader task ---------

static volatile int64_t wdt_deadline_us;  // 0: off
static volatile uint32_t wdt_timeout_ms;

void mp_wdt_enable(uint32_t ms) {
    wdt_timeout_ms = ms;
    wdt_deadline_us = esp_timer_get_time() + (int64_t)ms * 1000;
}

void mp_wdt_feed(void) {
    if (wdt_deadline_us) wdt_deadline_us = esp_timer_get_time() + (int64_t)wdt_timeout_ms * 1000;
}

void mp_wdt_disable(void) { wdt_deadline_us = 0; }

// From the reader task (main.c): when the script's deadline passed, stop
// everything with the interrupts off; the hardware watchdog, no longer fed,
// resets the chip (reset_cause() is then WDT_RESET)
void mp_wdt_check(void) {
    if (wdt_deadline_us && esp_timer_get_time() > wdt_deadline_us) {
        ets_printf("\r\nmicropython-rs: watchdog timeout, resetting\r\n");
        portENTER_CRITICAL();
        for (;;) {}
    }
}

// ---- files: the `vfs` partition (partitions.csv) ----------------------------
//
// The SDK's partition functions check every access against the partition's
// bounds: nothing outside it is written.

static const esp_partition_t *vfs;

static const esp_partition_t *vfs_partition(void) {
    if (!vfs) vfs = esp_partition_find_first(ESP_PARTITION_TYPE_DATA, 0x40, "vfs");
    return vfs;
}

// Its size in bytes (0: no such partition)
unsigned mp_vfs_size(void) { return vfs_partition() ? vfs_partition()->size : 0; }

int mp_vfs_read(unsigned off, uint8_t *buf, unsigned len) {
    return vfs_partition() && esp_partition_read(vfs, off, buf, len) == ESP_OK ? 0 : ERR_IO;
}

int mp_vfs_write(unsigned off, const uint8_t *data, unsigned len) {
    return vfs_partition() && esp_partition_write(vfs, off, data, len) == ESP_OK ? 0 : ERR_IO;
}

int mp_vfs_erase(unsigned off, unsigned len) {
    return vfs_partition() && esp_partition_erase_range(vfs, off, len) == ESP_OK ? 0 : ERR_IO;
}

// ---- the chip ---------------------------------------------------------------

// esp_restart() resets the chip the way the reset pin does: the RTC block
// records an external reset (and the SDK keeps its own hint only for a power
// on reset). mp_restart() leaves this word in RTC memory, which a reset keeps:
// the next boot is then a soft reset.
#define SOFT_RESET_MAGIC 0x50f7c0deu
static RTC_NOINIT_ATTR uint32_t soft_reset_magic;
static int soft_reset_boot = -1;

void mp_restart(void) {
    uart_wait_tx_done(UART_NUM_0, 200 / portTICK_PERIOD_MS);  // the console's last bytes
    soft_reset_magic = SOFT_RESET_MAGIC;
    esp_restart();
}

// Whether this boot came from mp_restart (read once: the word is cleared)
static int soft_boot(void) {
    if (soft_reset_boot < 0) {
        soft_reset_boot = soft_reset_magic == SOFT_RESET_MAGIC && esp_reset_reason() == ESP_RST_EXT;
        soft_reset_magic = 0;
    }
    return soft_reset_boot;
}

// machine's PWRON_RESET 1, HARD_RESET 2, WDT_RESET 3, DEEPSLEEP_RESET 4,
// SOFT_RESET 5
int mp_reset_cause(void) {
    if (soft_boot()) return 5;
    switch (esp_reset_reason()) {
    case ESP_RST_POWERON: return 1;
    case ESP_RST_INT_WDT:
    case ESP_RST_TASK_WDT:
    case ESP_RST_WDT: return 3;
    case ESP_RST_DEEPSLEEP: return 4;
    case ESP_RST_SW:
    case ESP_RST_FAST_SW: return 5;
    default: return 2;  // the RST pin (esptool's reset too), a crash
    }
}

// The reset reason as the SDK names it, for lscpu()
const char *mp_reset_text(void) {
    if (soft_boot()) return "soft reset (machine.reset)";
    switch (esp_reset_reason()) {
    case ESP_RST_POWERON: return "power on";
    case ESP_RST_EXT: return "reset pin";
    case ESP_RST_SW: return "soft reset";
    case ESP_RST_PANIC: return "crash (exception)";
    case ESP_RST_INT_WDT: return "interrupt watchdog";
    case ESP_RST_TASK_WDT: return "task watchdog";
    case ESP_RST_WDT: return "watchdog";
    case ESP_RST_DEEPSLEEP: return "wake from deep sleep";
    case ESP_RST_BROWNOUT: return "brownout";
    default: return "reset pin or unknown";
    }
}

// The station MAC address (6 bytes): unique_id()
void mp_mac(uint8_t *out) { esp_read_mac(out, ESP_MAC_WIFI_STA); }

unsigned mp_flash_size(void) { return spi_flash_get_chip_size(); }

// At boot: whether it was a soft reset, before anything else resets
void mp_reset_cause_init(void) { soft_boot(); }

void mp_hw_reset(void) {
    mp_pin_irq_reset();
    mp_pwm_reset();
    mp_i2c_reset();
    mp_spi_reset();
}
