.PHONY: up setup build release install test lint fmt check clean

# Start the app (builds first if needed)
up: setup
	cargo run

# Fail early with a clear message if the Rust toolchain is missing
setup:
	@command -v cargo >/dev/null || { echo "cargo not found: install Rust from https://rustup.rs"; exit 1; }

build: setup
	cargo build

release: setup
	cargo build --release

# Release build into ~/.local/bin (or BIN_DIR=...): a stable copy for agents' hooks while you
# rebuild. `install` rather than `cp`: copying over the old binary can get it killed at launch.
BIN_DIR ?= $(HOME)/.local/bin
install: release
	install -d "$(BIN_DIR)"
	install target/release/plex "$(BIN_DIR)/plex"

test: setup
	cargo test

lint: setup
	cargo clippy --all-targets -- -D warnings

fmt: setup
	cargo fmt

# Everything that must pass before finishing a task
check: setup
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test

clean:
	cargo clean
