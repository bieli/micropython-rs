# EXPERIMENTAL micropython-rs firmware for the Seeed XIAO STM32C5
# (STM32C5A3CG: Cortex-M33, 1 MB flash, 256 KB SRAM, two FDCAN), written
# from ST's device headers and the Zephyr board files without a board: it
# builds, links and runs in an emulator; nothing has run on a chip yet.
#
#   make uf2          # build; target/micropython-stm32c5.uf2 (and .bin)
#   make flash        # copy the UF2 to the XIAOC5BOOT drive (double-tap reset)
#   make build | clippy | size | emulate
#   make uf2 LEVEL=medium    # the interpreter's level: full (default), medium, minimal
#   make uf2 FLOAT=64        # 64-bit floats (in software; the FPU is single precision)
#   make uf2 UF2_FAMILY=0x.. # a UF2 family ID (none is published for the STM32C5)
#
# The console is USART1 on D6 (PA9, TX) and D7 (PA10, RX), 115200 8N1,
# through a 3.3 V USB-serial adapter (USB CDC on the USB-C port: not yet).
#
# Needs: rustup target add thumbv8m.main-none-eabihf; llvm-objcopy (rustup
# component add llvm-tools) for the .bin; tools/emulate.py: pip install unicorn

TARGET := thumbv8m.main-none-eabihf
ELF    := target/$(TARGET)/release/micropython-stm32c5
UF2    := target/micropython-stm32c5.uf2
BIN    := target/micropython-stm32c5.bin

LEVEL     ?= full
FLOAT     ?= 32
UF2_FAMILY ?=
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
OBJCOPY := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/lib/rustlib/*/bin/llvm-objcopy) llvm-objcopy)
DRIVE ?= $(firstword $(wildcard /media/$(USER)/XIAOC5BOOT /run/media/$(USER)/XIAOC5BOOT))

.PHONY: all build uf2 flash clippy size emulate clean

all: uf2

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

uf2: build
	python3 tools/uf2.py $(ELF) $(UF2) $(if $(UF2_FAMILY),--family $(UF2_FAMILY))
	$(OBJCOPY) -O binary $(ELF) $(BIN)
	python3 tools/size.py $(ELF)

flash: uf2
	@test -n "$(DRIVE)" || { echo "no XIAOC5BOOT drive: double-tap the reset button (or DRIVE=...)"; exit 1; }
	cp $(UF2) $(DRIVE)/ && sync

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

emulate: uf2
	python3 tools/emulate.py --check

clean:
	cargo clean
