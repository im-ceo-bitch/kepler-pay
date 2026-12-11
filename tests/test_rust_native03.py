"""Static wiring and reference vectors; does not execute Rust or PostgreSQL."""
from pathlib import Path
from spyderpay_core.sandbox.money_movement import terms
ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'


def test_fee_vectors_match_python_reference():
    assert terms(1) == (1,1,2)
    assert terms(100001) == (100001,501,100502)
    assert terms(1000000) == (1000000,5000,1005000)


def test_bank_ci_requires_dedicated_db_and_independent_verify():
    workflow = (ROOT/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_bank_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_bank_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_BANK_DSN:' in workflow
    assert 'native_card_p2p_recovery_and_ledger' in (ROOT/'ci/build_gate.py').read_text()


def test_no_public_bank_runtime_and_no_ledger_mutation_privileges():
    assert not any('NativeBank' in p.read_text() for p in (ROOT/'crates/api/src').rglob('*.rs'))
    schema = (ROOT/'ci/native_bank.sql').read_text()
    assert 'spyderpay_rust_native_bank' in schema
    assert 'GRANT DELETE' not in schema and 'GRANT TRUNCATE' not in schema
    assert 'journal_id uuid UNIQUE REFERENCES sp_journals' in schema
