# micropython-rs firmware for the WeAct Black Pill (STM32F411CEU6: Cortex-M4F,
# 512 KB flash, 128 KB SRAM), on stm32f4xx-hal.
#
#   make flash        # build, then write it through ST's ROM bootloader (DFU)
#   make bin | build | clippy | size | emulate
#   make backup       # only read the whole flash into ~/board-backups/blackpill-f411/ (DFU)
#   make flash LEVEL=medium  # the interpreter's level: full (default), medium, minimal
#   make flash FLOAT=64      # 64-bit floats (in software; the FPU is single precision)
#   make flash CONSOLE=uart  # the console on USART1, PA9 (TX) / PA10 (RX), 115200
#
# make flash restarts a board running this firmware into DFU (the 1200-baud
# touch, tools/flash.py). The first time: hold BOOT0, press and release NRST,
# release BOOT0. The console is the chip's USB (CDC-ACM, 0483:5740).
#
# Needs: rustup target add thumbv7em-none-eabihf; dfu-util; llvm-objcopy
# (rustup component add llvm-tools); tools/emulate.py: pip install unicorn

TARGET := thumbv7em-none-eabihf
ELF    := target/$(TARGET)/release/micropython-stm32f411
BIN    := target/micropython-stm32f411.bin

LEVEL     ?= full
FLOAT     ?= 32
CONSOLE   ?= usb
PYTHON    ?= python3
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)$(if $(filter uart,$(CONSOLE)),$(comma)uart-console)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
OBJCOPY := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/lib/rustlib/*/bin/llvm-objcopy) llvm-objcopy)

.PHONY: all build bin flash backup clippy size emulate clean

all: bin

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

bin: build
	$(OBJCOPY) -O binary $(ELF) $(BIN)
	python3 tools/size.py $(ELF)

flash: bin
	python3 tools/flash.py $(BIN)

BACKUP_DIR ?= $(HOME)/board-backups/blackpill-f411

backup:
	mkdir -p $(BACKUP_DIR)
	python3 tools/flash.py --backup $(BACKUP_DIR)/flash-$(shell date +%Y%m%d-%H%M%S).bin

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

# The emulator talks to the UART console (USB isn't modelled)
emulate:
	$(MAKE) bin CONSOLE=uart
	$(PYTHON) tools/emulate.py --check $(BIN)

clean:
	cargo clean
