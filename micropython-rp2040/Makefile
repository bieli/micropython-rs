# micropython-rs firmware for RP2040 boards (WIZnet W5500-EVB-Pico: RP2040 +
# W5500 Ethernet). Builds with stable Rust; flashing goes through the boot
# ROM's BOOTSEL mode with picotool (tools/flash.py), no probe.
#
#   make flash        # build, convert to UF2, get the board into BOOTSEL, write it
#   make build | uf2 | clippy | size
#
# Needs: rustup target add thumbv6m-none-eabi; picotool (on $PATH, $PICOTOOL
# or ~/apps/picotool).

TARGET := thumbv6m-none-eabi
ELF    := target/$(TARGET)/release/micropython-rp2040
UF2    := target/micropython-rp2040.uf2

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)

.PHONY: all build uf2 flash clippy size clean

all: flash

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release

uf2: build
	python3 tools/uf2.py $(ELF) $(UF2)

flash: uf2
	python3 tools/flash.py $(UF2)

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release -- -D warnings

clean:
	cargo clean
