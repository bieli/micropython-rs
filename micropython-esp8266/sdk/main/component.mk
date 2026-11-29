# The Rust library (built first by ../Makefile) with this component's C
RUST_LIB := $(COMPONENT_PATH)/../../rust/target/xtensa-esp8266-none-elf/release/libmicropython_esp8266.a
COMPONENT_ADD_LDFLAGS := -lmain $(RUST_LIB)
COMPONENT_ADD_LINKER_DEPS := $(RUST_LIB)
