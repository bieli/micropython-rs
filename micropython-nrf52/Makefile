# micropython-rs firmware for nRF52840 boards with the Adafruit UF2
# bootloader (nice!nano v2, SuperMini nRF52840). Builds with stable Rust;
# flashing is a copy of a UF2 file to the bootloader's USB drive (no probe).
#
#   make flash        # build, convert to UF2, copy it to the board
#   make build | uf2 | clippy | size
#   make flash LEVEL=medium  # the interpreter's level: full (default), medium, minimal
#   make flash FLOAT=64      # 64-bit floats (in software; the FPU is single precision)
#
# make flash restarts a board running this firmware into its bootloader
# (the 1200-baud touch, tools/flash.py). The first time, or after a crash
# before USB starts: short RST to GND twice quickly (no reset button).
#
# Needs: rustup target add thumbv7em-none-eabihf

TARGET := thumbv7em-none-eabihf
ELF    := target/$(TARGET)/release/micropython-nrf52
UF2    := target/micropython-nrf52.uf2

LEVEL     ?= full
FLOAT     ?= 32
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)

.PHONY: all build uf2 flash clippy size clean

all: flash

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

uf2: build
	python3 tools/uf2.py $(ELF) $(UF2)

flash: uf2
	python3 tools/flash.py $(UF2)

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

clean:
	cargo clean
