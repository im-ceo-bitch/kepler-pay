"""Static contract checks only. Native runtime PG test exercises real behavior."""
from pathlib import Path

RUST = Path(__file__).resolve().parents[1] / 'infrastructure/rust'


def test_transaction_bound_approval_is_mandatory():
    api = (RUST/'crates/api/src/native_api.rs').read_text()
    assert 'approval_required' in api
    assert 'runtime.authorized_transfer(' in api
    assert 'runtime.transfer(' not in api
    assert 'issue_transfer_proof' not in api
    assert '"oidc_mfa":false' in api


def test_consume_and_post_use_same_transaction():
    src = (RUST/'crates/storage/src/native_ledger/authorization.rs').read_text()
    consume = src.split('pub async fn authorized_transfer(',1)[1].split('#[cfg(test)]',1)[0]
    assert 'session_id=$2::text::uuid AND idem_key=$3 AND request_digest=$4' in consume
    assert 'confirmed_at IS NOT NULL AND consumed_at IS NULL AND expires_at>clock_timestamp()' in consume
    assert 'NativeLedger::transfer_in(tx, customer' in consume
    assert 'tx.commit()' not in consume


def test_disposable_schema_and_fixture_check():
    schema = (RUST/'ci/native_authorization.sql').read_text()
    assert 'spyderpay_rust_native_runtime' in schema
    assert 'UNIQUE(session_id,idem_key)' in schema
    assert 'proof_hash text' in schema
    fixture = (RUST/'ci/native_runtime_fixture.py').read_text()
    assert 'native_authorization.sql' in fixture and 'consumed_at IS NOT NULL' in fixture
