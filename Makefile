.PHONY: up setup build release test lint fmt check clean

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
