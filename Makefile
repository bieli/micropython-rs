# Target configuration
MIN_COVERAGE := 30
EMBEDDED_ARM := thumbv7em-none-eabihf
EMBEDDED_ESP32 := riscv32imc-unknown-none-elf

FILE ?= hello.py

.PHONY: all check test coverage run build-embedded levels clean cpython-expected hwtest

# Default target: run host tests, enforce coverage, and verify bare-metal compilation
all: test coverage build-embedded

# Fast syntax and type check for both host and embedded targets
check:
	cargo check
	cargo check --lib --target $(EMBEDDED_ARM)
	cargo check --lib --target $(EMBEDDED_ESP32)

# Run unit tests on the host
test:
	cargo test

# Enforce minimum line coverage threshold (exits non-zero if below MIN_COVERAGE)
coverage:
	cargo llvm-cov --lib --fail-under-lines $(MIN_COVERAGE)

# Run a Python script on the PC (micropython-pc: mpy-cli)
run:
	cargo run --manifest-path micropython-pc/Cargo.toml -- $(FILE)

# Verify that src/lib.rs compiles cleanly in strict #![no_std] mode
build-embedded:
	cargo build --lib --target $(EMBEDDED_ARM)
	cargo build --lib --target $(EMBEDDED_ESP32)

# The smaller feature levels (the default is full) and single precision
# floats: lints, tests and the bare-metal builds of each
levels:
	for level in minimal medium full,float32; do \
		cargo clippy --all-targets --no-default-features --features $$level -- -D warnings && \
		cargo test --no-default-features --features $$level && \
		cargo build --lib --target $(EMBEDDED_ARM) --no-default-features --features $$level || exit 1; \
	done
	# A PC's limits (micropython-pc): its interpreter is ~0.5 MB, so test
	# threads get a big stack, as mpy-cli's interpreter thread does
	cargo clippy --all-targets --features host -- -D warnings
	RUST_MIN_STACK=268435456 cargo test --features host

# Hardware regression tests on every connected board (tests/hardware/run.sh):
# make hwtest, make hwtest ARGS="--flash --slow"
hwtest:
	tests/hardware/run.sh $(ARGS)

# Regenerate the expected output of the CPython conformance scripts (needs python3)
cpython-expected:
	cd tests/cpython && for f in *.py; do python3 -B -W ignore "$$f" > "$${f%.py}.out"; done

# Remove build artifacts
clean:
	cargo clean
