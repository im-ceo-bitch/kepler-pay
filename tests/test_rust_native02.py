"""Static integration checks and Python reference vectors, not Rust execution."""
import importlib.util
from pathlib import Path
import uuid
from spyderpay_core.postgres.store import _digest

ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'


def test_native_digest_and_clearing_match_python():
    source = (ROOT / 'crates/storage/src/native_ledger.rs').read_text()
    digest = _digest(dict(op='transfer', source='00000000-0000-4000-8000-000000000001', target='00000000-0000-4000-8000-000000000002', amount=100000, tenant='native-ledger-test'))
    assert digest in source
    assert str(uuid.uuid5(uuid.NAMESPACE_URL, 'spyderpay-sandbox-clearing:native-ledger-test')) in source


def test_native_pg_fixture_and_reverse_check_required():
    spec = importlib.util.spec_from_file_location('native02_gate', ROOT / 'ci/build_gate.py')
    gate = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(gate)
    assert ('spyderpay-storage', 'native_ledger_pg', 'python_rust_shared_schema_transfer_parity', 'SPYDERPAY_RUST_NATIVE_LEDGER_DSN') in gate.PG_TESTS
    workflow = (ROOT / 'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_ledger_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_ledger_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_LEDGER_DSN:' in workflow


def test_port_is_not_exposed_as_public_api():
    api = ROOT / 'crates/api/src'
    assert not any('NativeLedger' in file.read_text() for file in api.rglob('*.rs'))
    role = (ROOT / 'ci/native_ledger.sql').read_text()
    assert 'spyderpay_rust_native_ledger' in role and 'NOBYPASSRLS' in role
    assert 'GRANT DELETE' not in role and 'GRANT TRUNCATE' not in role
