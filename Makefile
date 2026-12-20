.PHONY: check fmt fmt-check clippy test bench

BENCHES := bench_cold_scan bench_edit_latency bench_checkout_burst bench_idle bench_large_file

check: fmt-check clippy test

fmt:
	cargo fmt --all

fmt-check:
	cargo fmt --all -- --check

clippy:
	cargo clippy --locked --all-targets -- -D warnings

test:
	cargo test --locked --all-targets

# Not part of `check`: these take minutes and need real disk space. Each one runs in
# its own process so memory from one does not show up in the next. See docs/BENCH.md.
bench:
	@for name in $(BENCHES); do \
		cargo test --release --locked -p flash-engine --test bench_suite $$name -- --ignored --nocapture || exit 1; \
	done
	cargo test --release --locked -p flash-engine --test bench_restore -- --ignored --nocapture
	cargo test --release --locked -p flash-cli --test bench_paired -- --ignored --nocapture
	cargo test --release --locked -p flash-cli --test bench_doctor_pairs -- --ignored --nocapture
