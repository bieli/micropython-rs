// The ESP8266_RTOS_SDK side of micropython-rs: starts the interpreter (Rust,
// rust_main) in a FreeRTOS task and gives it the hardware as small C
// functions (mp_*), so the Rust side needs no bindings to the SDK's headers.
//
// The console is UART0 (the NodeMCU's CH340, 115200 8N1): a reader task
// hands every received byte to Rust (rust_rx), which keeps them in a ring
// and turns Ctrl-C into a stop request while a script runs.
//
// The interpreter's task runs just above the idle priority, so a script has
// the CPU to itself (sharing it with the idle task tick by tick, whose hook
// also sleeps until the next tick, made it 1.5 times slower). The SDK feeds
// the watchdog from the idle task, which a busy script starves: the reader
// task feeds it instead (every 20 ms), as MicroPython's VM does on this chip;
// Ctrl-C stops a script that never ends. The reader and, later, Wi-Fi run
// above the interpreter.
#include <stdio.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/gpio.h"
#include "driver/uart.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_clk.h"
#include "esp_heap_caps.h"
#include "esp_task_wdt.h"

// The interpreter's stack and object heap in bytes (FreeRTOS takes bytes
// on this port), from the Rust side: they depend on its features (Wi-Fi)
extern const unsigned MPY_STACK_BYTES, MPY_HEAP_BYTES;
#define MPY_STACK MPY_STACK_BYTES
#define MPY_HEAP MPY_HEAP_BYTES

void rust_main(unsigned stack_bytes, unsigned char *heap, unsigned heap_bytes);
void rust_rx(const unsigned char *data, int len);
void mp_wdt_check(void);
void mp_reset_cause_init(void);

// The NodeMCU's blue LED: GPIO2, lit when low
void mp_led(int on) { gpio_set_level(GPIO_NUM_2, on ? 0 : 1); }

// Sleeps at least `ms` (a tick is 10 ms; shorter: one tick)
void mp_delay_ms(unsigned ms) {
    TickType_t ticks = ms / portTICK_PERIOD_MS;
    vTaskDelay(ticks ? ticks : 1);
}

void mp_write(const char *data, size_t len) { uart_write_bytes(UART_NUM_0, data, len); }

long long mp_ticks_us(void) { return esp_timer_get_time(); }


// Free byte-accessible RAM (DRAM): the IRAM's 32-bit-only rest isn't usable
// for most of what the SDK allocates
unsigned mp_free_heap(void) { return heap_caps_get_free_size(MALLOC_CAP_8BIT); }

// The fewest bytes the calling task's stack has had free
unsigned mp_stack_low_water(void) { return uxTaskGetStackHighWaterMark(NULL); }

unsigned mp_cpu_mhz(void) { return esp_clk_cpu_freq() / 1000000; }

static void rx_task(void *arg) {
    uint8_t buf[64];
    for (;;) {
        mp_wdt_check();
        esp_task_wdt_reset();
        int n = uart_read_bytes(UART_NUM_0, buf, sizeof buf, 20 / portTICK_PERIOD_MS);
        if (n > 0) {
            rust_rx(buf, n);
        }
    }
}

// The object heap lives in IRAM, the 32-bit-only memory left over from the
// code (the only region with MALLOC_CAP_EXEC): the SDK's LoadStoreError
// handler completes byte and 16-bit loads and stores there, slower, which
// leaves the byte-accessible DRAM to the stack and to Wi-Fi
static unsigned heap_bytes;

static void mpy_task(void *heap) { rust_main(MPY_STACK, heap, heap ? heap_bytes : 0); }

void app_main(void) {
    mp_reset_cause_init();
    gpio_config_t led = {.pin_bit_mask = 1ULL << GPIO_NUM_2, .mode = GPIO_MODE_OUTPUT};
    gpio_config(&led);
    mp_led(0);
    uart_config_t uart = {
        .baud_rate = 115200,
        .data_bits = UART_DATA_8_BITS,
        .parity = UART_PARITY_DISABLE,
        .stop_bits = UART_STOP_BITS_1,
        .flow_ctrl = UART_HW_FLOWCTRL_DISABLE,
    };
    uart_param_config(UART_NUM_0, &uart);
    // A small RX buffer: the reader task moves the bytes on to the Rust
    // side's 1 KB ring at once; no TX buffer: writes wait for the FIFO
    uart_driver_install(UART_NUM_0, 256, 0, 0, NULL, 0);
    xTaskCreate(rx_task, "mpy_rx", 1280, NULL, 6, NULL);
    // As much of the IRAM as is left (it depends on the build: Wi-Fi's code
    // takes some), up to MPY_HEAP, less a little for the allocator
    unsigned iram = heap_caps_get_free_size(MALLOC_CAP_EXEC);
    heap_bytes = iram > 512 ? (iram - 256) & ~7u : 0;
    if (heap_bytes > MPY_HEAP) heap_bytes = MPY_HEAP;
    void *heap = NULL;
    while (heap_bytes >= 4096 && !(heap = heap_caps_malloc(heap_bytes, MALLOC_CAP_EXEC))) {
        heap_bytes -= 512;
    }
    if (!heap) {
        printf("micropython-rs: no IRAM for the object heap\n");
    }
    if (xTaskCreate(mpy_task, "micropython", MPY_STACK, heap, tskIDLE_PRIORITY + 1, NULL) != pdPASS) {
        printf("micropython-rs: no RAM for the interpreter's %u-byte stack (%u free)\n", MPY_STACK,
               heap_caps_get_free_size(MALLOC_CAP_8BIT));
    }
}
