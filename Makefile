.PHONY: up setup build release install test lint fmt quick check clean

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

# Each test binary runs through scripts/capped-test: stopped after TEST_CAP seconds (default
# 600; a whole run takes ~200s), failing with the names of the tests still running, instead of
# a hang stalling the run silently. Only here, not in `cargo run`.
CAPPED = --config "target.'cfg(all())'.runner = ['$(CURDIR)/scripts/capped-test']"

test: setup
	cargo test $(CAPPED)

lint: setup
	cargo clippy --all-targets -- -D warnings

fmt: setup
	cargo fmt

# While working: fmt check + lint, plus one test file when TEST is given (`make quick TEST=task`),
# stopped after 300s
quick: setup
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	$(if $(TEST),TEST_CAP=300 cargo test $(CAPPED) --test $(TEST))

# Everything that must pass before finishing a task: once, on the final commit
check: setup
	cargo fmt --check
	cargo clippy --all-targets -- -D warnings
	cargo test $(CAPPED)

clean:
	cargo clean
