# micropython-rs firmware for RP2040 boards (WIZnet W5500-EVB-Pico: RP2040 +
# W5500 Ethernet). Builds with stable Rust; flashing goes through the boot
# ROM's BOOTSEL mode with picotool (tools/flash.py), no probe.
#
#   make flash        # build, convert to UF2, get the board into BOOTSEL, write it
#   make build | uf2 | clippy
#   make flash LEVEL=medium  # the interpreter's level: full (default), medium, minimal
#   make flash FLOAT=32      # 32-bit floats (64-bit by default: no FPU, software either way)
#   make flash PORT=/dev/ttyACM1   # that board only, with several connected
#   make flash RAM_CODE=0    # the interpreter's hot loop from flash (default: from RAM)
#
# Needs: rustup target add thumbv6m-none-eabi; picotool (on $PATH, $PICOTOOL
# or ~/apps/picotool).

TARGET := thumbv6m-none-eabi
ELF    := target/$(TARGET)/release/micropython-rp2040
UF2    := target/micropython-rp2040.uf2

LEVEL     ?= full
FLOAT     ?= 64
RAM_CODE  ?= 1
# The board: w5500-evb-pico (default) or zero (the Waveshare RP2040-Zero)
BOARD     ?= w5500-evb-pico
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)$(if $(filter 1,$(RAM_CODE)),$(comma)ram-code)$(if $(filter zero,$(BOARD)),$(comma)board-zero)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)

.PHONY: all build uf2 flash clippy clean

all: flash

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

uf2: build
	python3 tools/uf2.py $(ELF) $(UF2)

# PORT=/dev/ttyACMn: that board only (with several connected)
flash: uf2
	python3 tools/flash.py $(UF2) $(if $(PORT),--port $(PORT))

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

clean:
	cargo clean
