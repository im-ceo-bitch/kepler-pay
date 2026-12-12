"""Static deployment/maintenance invariants; not Rust execution evidence."""
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_native_service_uses_binary_only_and_loopback():
    unit = (ROOT / 'infrastructure/systemd/spyderpay-native-sandbox.service').read_text()
    env = (ROOT / 'infrastructure/operations/native-sandbox.env.example').read_text()
    assert 'ExecStart=/opt/spyderpay-native/bin/spyderpay-api\n' in unit
    assert 'Restart=no\n' in unit and 'IPAddressDeny=any\nIPAddressAllow=localhost' in unit
    assert 'SPYDERPAY_RUST_MODE=native-synthetic-only' in env
    assert 'SPYDERPAY_RUST_BIND=127.0.0.1:' in env
    assert 'spyderpay_rust_native_runtime' in env
    assert 'SPYDERPAY_NATIVE_MAINTENANCE=synthetic-only' in env
    assert 'REPLACE_WITH_PROVISIONED_64_HEX_KEY' in env
    assert 'cargo build --locked --release -p spyderpay-api --bin spyderpay-api' in (ROOT / 'Makefile').read_text()


def test_worker_reconciles_and_only_expires_metadata():
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    worker = runtime.split('pub async fn maintenance(', 1)[1].split('pub async fn accounts(', 1)[0]
    assert worker.index('ledger.reconcile()') < worker.index('expire_runtime_metadata()')
    assert 'Error::Corrupt' in worker
    payment = (RUST/'crates/storage/src/native_ledger/bank/payment.rs').read_text()
    body = payment.split('async fn expire_runtime_metadata(', 1)[1].split('/// Trusted merchant fixture', 1)[0]
    assert 'self.bank.tx().await?' in body and 'Self::expire(&mut tx, now)' in body
    assert 'NativeBank::done(tx,' in body and 'deferred_due' in body
    assert not any(x in worker + body for x in ('run_due(', 'run_cycle(', 'NativeLedger::post(', 'confirm(', 'transfer_in(', 'refund('))


def test_worker_failure_and_shutdown_are_fail_closed():
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    main = (RUST/'crates/api/src/main.rs').read_text()
    assert 'try_acquire_owned()' in api.split('pub async fn maintenance_once',1)[1].split('pub fn stop',1)[0]
    assert 'self.stop();' in api and 'supervisor_state.stop();' in main
    assert 'MissedTickBehavior::Skip' in api
    assert re.search(r'timer\.tick\(\).*?self\.maintenance_once\(\)\.await\?', api, re.S)
    assert 'SignalKind::terminate()' in main and 'shutdown_tx.send(true)' in main
    assert main.index('let worker_result') < main.index('state.drain().await?')
    assert '"cutover_allowed":false' in api and '"autopay_worker":false' in api


def test_workspace_version_and_lock_match():
    cargo = tomllib.loads((RUST/'Cargo.toml').read_text())
    lock = tomllib.loads((RUST/'Cargo.lock').read_text())
    version = cargo['workspace']['package']['version']
    for name in ('spyderpay-api','spyderpay-domain','spyderpay-storage'):
        matches = [p for p in lock['package'] if p['name'] == name]
        assert len(matches) == 1 and matches[0]['version'] == version
    assert version == tomllib.loads((ROOT/'pyproject.toml').read_text())['project']['version']
