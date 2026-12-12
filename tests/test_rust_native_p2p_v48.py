"""Static safety invariants, not proof of successful Rust execution."""
from pathlib import Path
from tools.native_release_status import status
from tools.rust_migration_status import inventory
ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_p2p_is_native_only_and_operator_code_not_http():
    routes = set(map(tuple, inventory(ROOT)['rust_lab_routes']))
    for path in ('/native/v1/p2p/{op}/authorize', '/native/v1/p2p/{op}/execute', '/native/v1/card-challenges/{cid}/confirm'):
        assert ('POST', path) in routes
    assert ('POST', '/v3/sandbox/movement/p2p/{op}/execute') not in routes
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    assert 'issue_p2p_code' not in api
    assert 'tokio::spawn' in api.split('async fn card_p2p(',1)[1].split('async fn revoke(',1)[0]


def test_p2p_execution_checks_session_and_compliance_in_posting_transaction():
    bank = (RUST/'crates/storage/src/native_ledger/bank.rs').read_text()
    body = bank.split('async fn execute_runtime(',1)[1].split('async fn execute_in(',1)[0]
    assert body.index('NativeSecurity::authenticate(&mut tx, token)') < body.index('self.prepare_tx(&mut tx)') < body.index('self.execute_in(tx, now')
    assert body.count('NativeSecurity::authenticate') == 2
    execute = bank.split('async fn execute_in(',1)[1].split('pub async fn activity(',1)[0]
    assert execute.index('enforce_transfer(&mut tx, a, b, total)') < execute.index('NativeLedger::post_split(') < execute.index('Self::done(tx, public_op(&updated))')
    assert 'o.target_card=$3::text::uuid AND o.total=$4' in bank


def test_final_release_stays_closed_and_reports_current_version():
    report = status(ROOT)
    assert report['release'] == '0.48.0'
    assert not report['release_1_0_allowed'] and not report['real_money']
    fixture = (RUST/'ci/native_runtime_fixture.py').read_text()
    assert '[964_950,135_000,50,0,0]' in fixture
