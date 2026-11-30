# EXPERIMENTAL micropython-rs firmware for the Seeed XIAO nRF54LM20A
# (Nordic nRF54LM20A: Cortex-M33, 2036 KB RRAM, 511 KB SRAM), on nrf-pac,
# written without a board: it builds, links and runs in an emulator;
# nothing has run on a chip yet.
#
#   make hex          # build; target/micropython-nrf54lm20.hex (and .bin)
#   make flash        # through the board's SAMD11 (CMSIS-DAP): probe-rs, else OpenOCD
#   make build | clippy | size | emulate
#   make hex LEVEL=medium    # the interpreter's level: full (default), medium, minimal
#   make hex FLOAT=64        # 64-bit floats
#
# The console is UARTE20 (P1.11 TX, P1.10 RX, 115200), which the SAMD11
# bridges to the USB-C port as a CDC-ACM serial port.
#
# Needs: rustup target add thumbv8m.main-none-eabihf; llvm-objcopy (rustup
# component add llvm-tools); for flash: probe-rs (or OpenOCD with the
# nRF54L target, as Zephyr's runner); tools/emulate.py: pip install unicorn

TARGET := thumbv8m.main-none-eabihf
ELF    := target/$(TARGET)/release/micropython-nrf54lm20
HEX    := target/micropython-nrf54lm20.hex
BIN    := target/micropython-nrf54lm20.bin

LEVEL     ?= full
FLOAT     ?= 32
PYTHON    ?= python3
CHIP      ?= nRF54LM20A_xxAA
comma     := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)

GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
OBJCOPY := $(firstword $(wildcard $(HOME)/.rustup/toolchains/stable-*/lib/rustlib/*/bin/llvm-objcopy) llvm-objcopy)

.PHONY: all build hex flash clippy size emulate clean

all: hex

build:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo build --release $(FEATURES_FLAG)

hex: build
	$(OBJCOPY) -O ihex $(ELF) $(HEX)
	$(OBJCOPY) -O binary $(ELF) $(BIN)
	python3 tools/size.py $(ELF)

# probe-rs's name for the chip may differ by version: CHIP=... (probe-rs chip list | grep -i 54LM)
flash: hex
	probe-rs download --chip $(CHIP) $(ELF) && probe-rs reset --chip $(CHIP)

clippy:
	MPY_GIT_COMMIT="$(GIT_COMMIT)" cargo clippy --release $(FEATURES_FLAG) -- -D warnings

size: build
	python3 tools/size.py $(ELF)

emulate: hex
	$(PYTHON) tools/emulate.py --check $(BIN)

clean:
	cargo clean
