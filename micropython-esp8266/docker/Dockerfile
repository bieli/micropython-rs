# The ESP8266 build environment: the Rust ESP toolchain (its LLVM has the
# xtensa-esp8266-none-elf target, built with -Zbuild-std) from the image the
# ESP32 firmware uses, plus Espressif's LX106 GCC 8.4 and ESP8266_RTOS_SDK
# v3.4 (FreeRTOS, the drivers, Wi-Fi), which link the Rust library into the
# firmware. Built by `make image` (micropython-esp8266/Makefile). The SDK's
# submodules aren't fetched recursively: libcoap's own tinydtls submodule
# no longer clones (CoAP isn't used).
FROM espressif/idf-rust:esp32_latest

USER root
RUN apt-get update \
 && apt-get install -y --no-install-recommends flex bison gperf libncurses-dev python3-venv \
 && rm -rf /var/lib/apt/lists/*

RUN mkdir -p /opt/esp8266 && cd /opt/esp8266 \
 && curl -sSL https://dl.espressif.com/dl/xtensa-lx106-elf-gcc8_4_0-esp-2020r3-linux-amd64.tar.gz | tar xz \
 && git clone -b v3.4 --depth 1 https://github.com/espressif/ESP8266_RTOS_SDK.git \
 && cd ESP8266_RTOS_SDK && git submodule update --init --depth 1 && cd .. \
 && python3 -m venv /opt/esp8266/venv \
 && /opt/esp8266/venv/bin/pip install --no-cache-dir -r ESP8266_RTOS_SDK/requirements.txt \
 && chown -R esp:esp /opt/esp8266

ENV IDF_PATH=/opt/esp8266/ESP8266_RTOS_SDK \
    PATH=/opt/esp8266/venv/bin:/opt/esp8266/xtensa-lx106-elf/bin:$PATH
USER esp
