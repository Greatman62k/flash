.PHONY: check fmt fmt-check clippy test

check: fmt-check clippy test

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

clippy:
	cargo clippy --locked --all-targets -- -D warnings

test:
	cargo test --locked --all-targets
