"""Static CI wiring and Python policy reference, not Rust execution."""
from datetime import datetime, timezone, timedelta
from pathlib import Path
import pytest
import re
from spyderpay_core.postgres.compliance import evaluate, POLICY
from spyderpay_core.ledger import PaymentError
ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'


def test_reference_risk_boundaries():
    now = datetime.now(timezone.utc)
    for tier, (single, daily, count) in POLICY.items():
        review = dict(decision='approved', kyc='verified', screening='clear', tier=tier,
                      created_at=now-timedelta(minutes=1), decided_at=now)
        evaluate(review, single, daily-single, count-1, now)
        for amount, volume, velocity in [(single+1,0,0), (1,daily,0), (1,0,count)]:
            with pytest.raises(PaymentError):
                evaluate(review, amount, volume, velocity, now)
        with pytest.raises(PaymentError):
            evaluate(dict(review, created_at=now-timedelta(hours=25)), 1,0,0,now)


def test_security_isolated_and_required():
    workflow = (ROOT/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_security_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_security_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_SECURITY_DSN:' in workflow
    assert 'native_security_session_compliance_and_velocity' in (ROOT/'ci/build_gate.py').read_text()
    assert not any('NativeSecurity' in p.read_text() for p in (ROOT/'crates/api/src').rglob('*.rs'))


def test_scope_auth_and_compliance_in_same_transaction():
    code = (ROOT/'crates/storage/src/native_ledger/security.rs').read_text()
    ledger = (ROOT/'crates/storage/src/native_ledger.rs').read_text()
    assert re.search(r'NativeLedger::transfer_in\(\s*tx,\s*role\.customer\(\)\?', code)
    assert 'FOR UPDATE' in code and 'spyderpay-risk-owner-v1' in code
    assert ledger.index('security::enforce_transfer(&mut tx') < re.search(r'Self::post\(\s*&mut tx,\s*actor\.subject\(\),\s*"transfer"', ledger).start()
    schema = (ROOT/'ci/native_security.sql').read_text()
    assert 'token_hash text UNIQUE' in schema and 'UPDATE(revoked_at)' in schema
    assert not any('GRANT UPDATE' in line or 'GRANT DELETE' in line for line in schema.splitlines())
