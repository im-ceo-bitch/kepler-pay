"""Static route/authorization boundaries, not Rust execution evidence."""
from pathlib import Path
from tools.rust_migration_status import inventory

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_candidate_routes_are_admitted_but_debits_are_not():
    routes = set(map(tuple, inventory(ROOT)['rust_lab_routes']))
    for method, path in [
        ('GET', '/v3/cards/bank'),
        ('POST', '/v3/sandbox/movement/p2p'),
        ('POST', '/v3/sandbox/payments/checkout'),
        ('GET', '/v3/sandbox/autopay/mandates'),
        ('POST', '/v3/sandbox/autopay/mandates'),
        ('POST', '/v3/sandbox/services/accounts/{aid}/invoice'),
    ]:
        assert (method, path) in routes
    for path in ['/v3/transfers', '/v3/sandbox/movement/p2p/{op}/execute',
                 '/v3/sandbox/payments/checkout/{op}/execute',
                 '/v3/sandbox/autopay/mandates/{mid}/approve',
                 '/v3/sandbox/autopay/mandates/{mid}/resume']:
        assert ('POST', path) not in routes
    assert inventory(ROOT)['rust_matching_v3_routes'] == 30


def test_session_guard_and_service_owner_check_survive_runtime_merge():
    runtime = (RUST/'crates/storage/src/native_ledger/service_runtime.rs').read_text()
    body = runtime.split('pub async fn financial(', 1)[1].split('pub async fn revoke', 1)[0]
    assert body.index('NativeSecurity::authenticate') < body.index('BankScope::fixture') < body.index('match action')
    assert 'tx.rollback().await?' in body
    for method in ['.execute(', '.confirm(', '.refund(', '.run_due(', '.reserve_movement(']:
        assert method not in body
    payment = (RUST/'crates/storage/src/native_ledger/bank/payment.rs').read_text()
    assert payment.count('Database::NativeBusiness | Database::NativeRuntime') == 3
    assert 'business::check_service_owner(&mut tx, offer, scope.owner())' in payment
    assert 'business::service_can_pay(&mut tx, &v)' in payment


def test_fixture_independently_checks_no_debits_from_preparations():
    fixture = (RUST/'ci/native_runtime_fixture.py').read_text()
    assert "state='cancelled' AND journal_id IS NULL" in fixture
    assert 'SELECT count(*) FROM sp_native_pay_runs' in fixture
    assert 'SELECT debt,saved FROM sp_native_service_debt' in fixture
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    assert 'financial_action(path, request.method(), false).is_some() || preparation_path' in api
    assert 'serde(deny_unknown_fields)' in api
    assert 'tokio::spawn' in api.split('async fn financial(',1)[1].split('struct Transfer',1)[0]
