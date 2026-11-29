// The ESP8266_RTOS_SDK side of micropython-rs: starts the Rust code in a
// FreeRTOS task and gives it the hardware as small C functions (mp_*), so
// the Rust side needs no bindings to the SDK's headers.
#include <stdio.h>

#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "driver/gpio.h"
#include "esp_system.h"

void rust_main(void);

// The NodeMCU's blue LED: GPIO2, lit when low
void mp_led(int on) { gpio_set_level(GPIO_NUM_2, on ? 0 : 1); }

void mp_delay_ms(unsigned ms) { vTaskDelay(ms / portTICK_PERIOD_MS ? ms / portTICK_PERIOD_MS : 1); }

void mp_write(const char *data, size_t len) {
    fwrite(data, 1, len, stdout);
    fflush(stdout);
}

static void rust_task(void *arg) { rust_main(); }

void app_main(void) {
    gpio_config_t led = {.pin_bit_mask = 1ULL << GPIO_NUM_2, .mode = GPIO_MODE_OUTPUT};
    gpio_config(&led);
    printf("micropython-rs ESP8266: free heap %u bytes\n", esp_get_free_heap_size());
    xTaskCreate(rust_task, "micropython", 4096, NULL, 5, NULL);
}
