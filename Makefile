.PHONY: fmt lint test check run

fmt:
	cargo fmt --all

lint:
	cargo clippy --all-targets --locked -- -D warnings && cargo clippy --no-default-features --all-targets --locked -- -D warnings

test:
	cargo test --locked && cargo test --locked --no-default-features

check: fmt lint test

run:
	cargo run --locked
