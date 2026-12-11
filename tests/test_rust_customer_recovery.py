"""Static integration checks. Runtime behavior is exercised by native_runtime_pg."""
from pathlib import Path
import tomllib
from tools.rust_migration_status import inventory

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_native_recovery_routes_do_not_enable_payment():
    routes = set(map(tuple, inventory(ROOT)['rust_lab_routes']))
    assert {('GET', '/v3/accounts/{account_id}/activity'),
            ('GET', '/v3/invoices/{invoice_id}/receipt'),
            ('POST', '/v3/transfers/resolution'),
            ('POST', '/v3/transfers/cancel')} <= routes
    assert ('POST', '/v3/transfers') not in routes
    assert ('POST', '/v3/invoices/{invoice_id}/pay') not in routes
    assert not inventory(ROOT)['runtime_cutover_allowed']


def test_fixture_access_and_reference_records():
    fixture = (RUST / 'ci/native_runtime_fixture.py').read_text()
    assert 'GRANT SELECT ON sp_invoices,sp_amount_refunds' in fixture
    assert 'p.pay_invoice(' in fixture and 'p.refund_invoice(' in fixture
    assert 'result->>' in fixture
    e2e = (RUST / 'crates/api/tests/native_runtime_pg.rs').read_text()
    assert 'CANCEL_KEY' in e2e and 'refunded_total' in e2e


def test_workspace_lock_versions():
    version = tomllib.loads((RUST / 'Cargo.toml').read_text())['workspace']['package']['version']
    lock = tomllib.loads((RUST / 'Cargo.lock').read_text())
    assert {p['name']: p['version'] for p in lock['package'] if p['name'].startswith('spyderpay-')} == {
        'spyderpay-api': version, 'spyderpay-domain': version, 'spyderpay-storage': version}
