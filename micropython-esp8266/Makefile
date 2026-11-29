# micropython-rs firmware for the ESP8266 (NodeMCU V3): a Rust library
# (rust/) linked into an ESP8266_RTOS_SDK app (sdk/), built inside Docker
# (docker/Dockerfile: the Rust ESP toolchain, LX106 GCC, the SDK), flashed
# with esptool.py (espflash no longer supports the ESP8266).
#
#   make image                 # build the Docker image once (about 3.7 GB)
#   make flash                 # build, flash over the CH340 (PORT=/dev/ttyUSB0)
#   make flash LEVEL=medium    # the interpreter's level: full (default), medium, minimal
#   make flash FLOAT=32        # 32-bit floats (64-bit by default: no FPU, software either way)
#   make flash FEATURES=wifi   # Wi-Fi (network, ntptime): a smaller stack, fewer nested calls
#   make build | monitor | clean
#
# Needs: Docker, esptool (pip install esptool), pyserial.

IMAGE    := micropython-rs/esp8266-build:v1
PORT     ?= /dev/ttyUSB0
BAUD     ?= 460800
LEVEL    ?= full
FLOAT    ?= 64
FEATURES ?=
comma    := ,
FEATURES_FLAG := --no-default-features --features $(LEVEL)$(if $(filter 32,$(FLOAT)),$(comma)float32)$(if $(FEATURES),$(comma)$(FEATURES))
# The repository (the Rust crate's path dependencies live there)
REPO     := $(abspath ..)
CACHE    := $(abspath rust/target/cargo-registry)
APP      := sdk/build/micropython-esp8266.bin
GIT_COMMIT := $(shell git -C .. describe --always --dirty --abbrev=7 --exclude='*' 2>/dev/null)
# Extra `docker run` options. CI, whose checkout isn't owned by the image's user:
#   DOCKER_FLAGS="--user root -e RUSTUP_HOME=/home/esp/.rustup -e CARGO_HOME=/home/esp/.cargo"
DOCKER_FLAGS ?=
DOCKER   := docker run --rm $(DOCKER_FLAGS) -v "$(REPO)":/workspace -v "$(CACHE)":/home/esp/.cargo/registry \
            -e MPY_GIT_COMMIT="$(GIT_COMMIT)" -w /workspace/micropython-esp8266 $(IMAGE)

.PHONY: all image build flash monitor clean

all: flash

image:
	docker build -t $(IMAGE) docker/

# The Rust library first, then the SDK app links it (defconfig: sdkconfig
# from sdkconfig.defaults, again whenever the defaults change)
build:
	mkdir -p $(CACHE)
	$(DOCKER) bash -c "source /home/esp/export-esp.sh && cd rust && cargo build --release $(FEATURES_FLAG) \
		&& cd ../sdk && { [ sdkconfig -nt sdkconfig.defaults ] || { rm -f sdkconfig && make defconfig > /dev/null; }; } && make -j8"

flash: build
	python3 -m esptool --chip esp8266 --port $(PORT) --baud $(BAUD) write_flash -z \
		--flash_mode keep --flash_freq keep --flash_size keep \
		0x0 sdk/build/bootloader/bootloader.bin \
		0x8000 sdk/build/partitions.bin \
		0x10000 $(APP)

monitor:
	python3 -m serial.tools.miniterm --raw $(PORT) 115200

clean:
	rm -rf rust/target/xtensa-esp8266-none-elf sdk/build sdk/sdkconfig sdk/sdkconfig.old
