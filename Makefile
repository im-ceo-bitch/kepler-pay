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
	cd infrastructure/rust && cargo check --locked --workspace --all-targets
rust-test:
	cd infrastructure/rust && cargo test --locked --workspace
rust-build:
	cd infrastructure/rust && cargo build --locked --workspace --release
rust-pg:
	cd infrastructure/rust && cargo test --locked -p spyderpay-api --test http_contract -- --ignored

.PHONY: rust-ledger-pg rust-r02-vectors
rust-ledger-pg:
	cd infrastructure/rust && cargo test --locked -p spyderpay-storage --test r02_pg -- --ignored
rust-r02-vectors:
	python -m pytest -q tests/test_rust_r02_vectors.py

.PHONY: rust-r03-vectors rust-r03-test
rust-r03-vectors:
	python -m pytest -q tests/test_rust_r03_vectors.py
rust-r03-test:
	cd infrastructure/rust && cargo test --locked -p spyderpay-domain --test r03

.PHONY: rust-r04-vectors rust-r04-test
rust-r04-vectors:
	python -m pytest -q tests/test_rust_r04_vectors.py
rust-r04-test:
	cd infrastructure/rust && cargo test --locked -p spyderpay-domain --test r04
	cd infrastructure/rust && cargo test --locked -p spyderpay-domain --lib recurring_business

.PHONY: rust-r05-test
rust-r05-test:
	cd infrastructure/rust && cargo test --locked -p spyderpay-domain --test r05
	cd infrastructure/rust && cargo test --locked -p spyderpay-domain --lib security
	cd infrastructure/rust && cargo test --locked -p spyderpay-storage --test r05_checkpoint

.PHONY: rust-r06-pg rust-acceptance
rust-r06-pg:
	cd infrastructure/rust && cargo test --locked -p spyderpay-storage --test r06_runtime_pg -- --ignored
rust-acceptance:
	python -m pytest -q tests/test_rust_r02_vectors.py tests/test_rust_r03_vectors.py tests/test_rust_r04_vectors.py
	python infrastructure/rust/ci/build_gate.py --postgres

.PHONY: rust-bootstrap-lock rust-verify
rust-bootstrap-lock:
	python infrastructure/rust/ci/build_gate.py --bootstrap-lock
rust-verify:
	python infrastructure/rust/ci/build_gate.py

# Native server executable only; no Python runtime in this target.
.PHONY: rust-native-build
rust-native-build:
	cd infrastructure/rust && cargo build --locked --release -p spyderpay-api --bin spyderpay-api
