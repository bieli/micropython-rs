# EXPERIMENTAL micropython-rs firmware for the Seeed XIAO RP2350 (Raspberry
# Pi RP2350A, two Cortex-M33, 520 KB SRAM, 2 MB flash), on rp235x-hal,
# written without a board: it builds and links, and its UART-console build
# runs in an emulator; nothing has run on a chip yet.
#
#   make uf2          # build; target/micropython-rp2350.uf2
#   make flash        # BOOTSEL (1200-baud touch, or hold BOOT while plugging in), picotool 2.x
#   make build | clippy | size | emulate
#   make uf2 LEVEL=medium    # the interpreter's level: full (default), medium, minimal
#   make uf2 FLOAT=64        # 64-bit floats
#   make uf2 CONSOLE=uart    # the console on UART0, D6 (GP0, TX) / D7 (GP1, RX), 115200
#
# The console is the chip's USB (CDC-ACM, 2e8a:000a).
#
# Needs: rustup target add thumbv8m.main-none-eabihf; picotool 2.x for flash

TARGET := thumbv8m.main-none-eabihf
ELF    := target/$(TARGET)/release/micropython-rp2350
UF2    := target/micropython-rp2350.uf2
BIN    := target/micropython-rp2350.bin

LEVEL     ?= full
FLOAT     ?= 32
CONSOLE   ?= usb
PYTHON    ?= python3
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)$(if $(filter uart,$(CONSOLE)),$(comma)uart-console)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
OBJCOPY := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/lib/rustlib/*/bin/llvm-objcopy) llvm-objcopy)

.PHONY: all build uf2 flash clippy size emulate clean

all: uf2

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

uf2: build
	python3 tools/uf2.py $(ELF) $(UF2)
	python3 tools/size.py $(ELF)

flash: uf2
	python3 tools/flash.py $(UF2)

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

# The emulator talks to the UART console (USB isn't modelled)
emulate:
	$(MAKE) build CONSOLE=uart
	$(OBJCOPY) -O binary $(ELF) $(BIN)
	$(PYTHON) tools/emulate.py --check $(BIN)

clean:
	cargo clean
