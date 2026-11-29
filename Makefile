.PHONY: all build test check fmt clippy clean

all: build

# soroban-sdk v30 requires stellar-cli v30+ so the contract spec is shaken
# correctly; a plain `cargo build` is not a supported release build.
build:
	stellar contract build

test:
	cargo test

check:
	cargo check --all-targets

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --all-targets -- -D warnings

clean:
	cargo clean
