# EXPERIMENTAL micropython-rs firmware for the WCH CH585 (QingKe V3C
# RISC-V, 128 KB SRAM, 448 KB flash), written from the datasheet and WCH's
# SDK without a board: it builds and links, nothing has run on a chip yet.
#
#   make bin          # build; target/micropython-ch585.bin and .hex
#   make flash        # write it with wchisp (USB: PB22 to GND at power-up)
#   make build | clippy | size
#   make bin LEVEL=medium    # the interpreter's level: full (default), medium, minimal
#   make bin FLOAT=32        # 32-bit floats (no FPU either way)
#
# The console is UART1: PA9 TX, PA8 RX, 115200 8N1, through a USB-serial
# adapter (3.3 V).
#
# Needs: rustup target add riscv32imc-unknown-none-elf; llvm-objcopy (rustup
# component add llvm-tools); for flash: wchisp (cargo install wchisp) or
# WCH's WCHISPTool.

TARGET := riscv32imc-unknown-none-elf
ELF    := target/$(TARGET)/release/micropython-ch585
BIN    := target/micropython-ch585.bin
HEX    := target/micropython-ch585.hex

LEVEL     ?= full
FLOAT     ?= 64
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
OBJCOPY := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/lib/rustlib/*/bin/llvm-objcopy) llvm-objcopy)

.PHONY: all build bin flash clippy size clean

all: bin

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

bin: build
	$(OBJCOPY) -O binary $(ELF) $(BIN)
	$(OBJCOPY) -O ihex $(ELF) $(HEX)
	python3 tools/size.py $(ELF)

flash: bin
	wchisp flash $(BIN)

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

clean:
	cargo clean
