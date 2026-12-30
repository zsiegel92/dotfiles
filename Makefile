manifest := compiled/Cargo.toml
binary := compiled/target/release/fz

.PHONY: build fmt fmt-check lint test test-rust test-smoke test-shell check
build:
	cargo build --release --locked --manifest-path $(manifest)

fmt:
	cargo fmt --manifest-path $(manifest)

fmt-check:
	cargo fmt --manifest-path $(manifest) --check

lint:
	cargo clippy --locked --manifest-path $(manifest) --all-targets -- -D warnings

test: test-rust test-smoke test-shell

test-rust:
	cargo test --locked --manifest-path $(manifest)

test-smoke: build
	uv run --script compiled/tests/smoke.py $(binary)

test-shell:
	bin/helpers/test_git_tui

check: fmt-check lint test
