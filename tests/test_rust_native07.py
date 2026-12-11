"""Static guard and SDK wire contract checks; no claim to Rust execution."""
from pathlib import Path
from tools.rust_migration_status import inventory
ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_single_runtime_database_and_required_http_test():
    workflow = (RUST/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_runtime_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_runtime_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_RUNTIME_DSN:' in workflow
    assert 'native_runtime_http_and_shared_ledger' in (RUST/'ci/build_gate.py').read_text()
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    assert 'NativeSecurity::runtime_fixture(dsn)' in runtime and 'NativeBusiness::runtime(dsn,key)' in runtime


def test_v3_approval_is_not_bypassed():
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    sdk = (ROOT/'integrations/wallet-ios/Sources/SpyderPayKit/WalletAPI.swift').read_text()
    assert 'approval:confirmed.approval_id' in sdk
    assert '.route("/v3/accounts",get(accounts))' in api
    assert '.route("/v3/transfers"' not in api
    assert 'rust_v3_parity_incomplete' in api and 'cutover_allowed":false' in api
    assert 'run_due' not in api and 'reserve_movement' not in api and 'issue_customer' not in api
    assert inventory(ROOT)['rust_matching_v3_routes'] == 1


def test_money_path_and_account_directory_are_session_scoped():
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    assert 'self.security.transfer(token,source,target,amount,key)' in runtime
    assert 'NativeSecurity::authenticate(&mut tx,token)' in runtime
    assert 'tenant_id=$1 AND owner_id=$2' in runtime
    main = (RUST/'crates/api/src/main.rs').read_text()
    assert 'native-synthetic-only' in main and 'validate_config("test",' in main
