.PHONY: unit pg test migrate
unit:
	python -m pytest -q tests --ignore=tests/postgres
pg:
	python -m pytest -q tests/postgres
test: unit pg
migrate:
	python tools/migrate_postgres.py

.PHONY: rust-check rust-test rust-build rust-pg
rust-check:
	cargo check --manifest-path infrastructure/rust/Cargo.toml --workspace
rust-test:
	cargo test --manifest-path infrastructure/rust/Cargo.toml --workspace
rust-build:
	cargo build --manifest-path infrastructure/rust/Cargo.toml --workspace --release
rust-pg:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-api --test http_contract -- --ignored

.PHONY: rust-ledger-pg rust-r02-vectors
rust-ledger-pg:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-storage --test r02_pg -- --ignored
rust-r02-vectors:
	python -m pytest -q tests/test_rust_r02_vectors.py

.PHONY: rust-r03-vectors rust-r03-test
rust-r03-vectors:
	python -m pytest -q tests/test_rust_r03_vectors.py
rust-r03-test:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-domain --test r03

.PHONY: rust-r04-vectors rust-r04-test
rust-r04-vectors:
	python -m pytest -q tests/test_rust_r04_vectors.py
rust-r04-test:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-domain --test r04
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-domain --lib recurring_business

.PHONY: rust-r05-test
rust-r05-test:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-domain --test r05
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-domain --lib security
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-storage --test r05_checkpoint

.PHONY: rust-r06-pg rust-acceptance
rust-r06-pg:
	cargo test --manifest-path infrastructure/rust/Cargo.toml -p spyderpay-storage --test r06_runtime_pg -- --ignored
rust-acceptance:
	python -m pytest -q tests/test_rust_r02_vectors.py tests/test_rust_r03_vectors.py tests/test_rust_r04_vectors.py
	cargo generate-lockfile --manifest-path infrastructure/rust/Cargo.toml
	cargo check --manifest-path infrastructure/rust/Cargo.toml --workspace --all-targets --locked
	cargo test --manifest-path infrastructure/rust/Cargo.toml --workspace --locked
	cargo test --manifest-path infrastructure/rust/Cargo.toml --workspace --locked -- --ignored
	cargo build --manifest-path infrastructure/rust/Cargo.toml --workspace --release --locked
