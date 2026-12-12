"""Static guard and SDK wire contract checks; no claim to Rust execution."""
from pathlib import Path
import re
from tools.rust_migration_status import inventory
ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_single_runtime_database_and_required_http_test():
    workflow = (RUST/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_runtime_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_runtime_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_RUNTIME_DSN:' in workflow
    assert 'native_runtime_http_and_shared_ledger' in (RUST/'ci/build_gate.py').read_text()
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    assert 'NativeSecurity::runtime_fixture(dsn)' in runtime and re.search(r'NativeBusiness::runtime\(dsn,\s*key\)', runtime)


def test_v3_approval_is_not_bypassed():
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    sdk = (ROOT/'integrations/wallet-ios/Sources/SpyderPayKit/WalletAPI.swift').read_text()
    assert 'approval:confirmed.approval_id' in sdk
    assert re.search(r'\.route\(\s*"/v3/accounts"\s*,\s*get\(accounts\)\)', api)
    assert not re.search(r'\.route\(\s*"/v3/transfers"', api)
    assert 'rust_v3_parity_incomplete' in api and 'cutover_allowed":false' in api
    assert 'run_due' not in api and 'reserve_movement' not in api and 'issue_customer' not in api
    assert inventory(ROOT)['rust_matching_v3_routes'] == 30


def test_money_path_and_account_directory_are_session_scoped():
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    authorization = (RUST/'crates/storage/src/native_ledger/authorization.rs').read_text()
    assert 'NativeLedger::transfer_in(tx, customer, &source, &target, amount, key, true)' in authorization
    assert 'NativeSecurity::authenticate(&mut tx, token)' in authorization
    assert re.search(r'NativeSecurity::authenticate\(&mut tx,\s*token\)', runtime)
    assert 'tenant_id=$1 AND owner_id=$2' in runtime
    main = (RUST/'crates/api/src/main.rs').read_text()
    assert 'native-synthetic-only' in main and re.search(r'validate_config\(\s*"test"\s*,', main)
