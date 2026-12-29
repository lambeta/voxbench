# Makefile for the tinyasr_bridge subprocess adapter (GPL-3.0, see LICENSE).
#
#   make                        # build build/tinyasr_bridge
#   make TINYASR_DIR=/path/to/tinyasr   # point at a TinyASR checkout
#   make LIBTINYASR=/path/libtinyasr.a  # override the static library path

TINYASR_DIR ?= /tmp/tinyasr-test
LIBTINYASR ?= $(TINYASR_DIR)/target/release/libtinyasr.a
CC ?= clang
CFLAGS ?= -O2 -Wall -Wextra -std=c99
INCLUDES := -I$(TINYASR_DIR)/include

UNAME_S := $(shell uname -s)
ifeq ($(UNAME_S),Linux)
    LDLIBS := -lm -lpthread -ldl
endif
ifeq ($(UNAME_S),Darwin)
    LDLIBS := -lm -lpthread -framework Accelerate
endif

all: build/tinyasr_bridge

build:
	mkdir -p build

build/tinyasr_bridge: tinyasr_bridge.c $(LIBTINYASR) | build
	$(CC) $(CFLAGS) $(INCLUDES) -o $@ tinyasr_bridge.c $(LIBTINYASR) $(LDLIBS)

clean:
	rm -rf build

.PHONY: all clean
