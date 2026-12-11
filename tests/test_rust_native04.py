"""Static wiring plus Python reference vectors; no claim of Rust execution."""
from datetime import datetime, timezone
from pathlib import Path
from spyderpay_core.sandbox.autopay import next_date

ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'


def epoch(year, month, day):
    return int(datetime(year, month, day, 12, 30, tzinfo=timezone.utc).timestamp())


def test_calendar_reference_keeps_original_day_after_february():
    for year, feb in [(2027,28),(2028,29)]:
        first = epoch(year,1,31)
        second = next_date(first,first,'monthly')
        assert second == epoch(year,2,feb)
        assert next_date(first,second,'monthly') == epoch(year,3,31)
        assert next_date(first,first,'daily') == first+86400
        assert next_date(first,first,'weekly') == first+7*86400


def test_payment_ci_required_and_separate():
    workflow = (ROOT/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_payment_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_payment_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_PAYMENT_DSN:' in workflow
    assert 'native_payment_refund_and_autopay' in (ROOT/'ci/build_gate.py').read_text()


def test_payment_only_private_fixture_and_append_only_financial_evidence():
    assert not any('NativePayment' in p.read_text() for p in (ROOT/'crates/api/src').rglob('*.rs'))
    schema = (ROOT/'ci/native_payment.sql').read_text()
    assert 'spyderpay_rust_native_payment' in schema
    assert 'GRANT DELETE' not in schema and 'GRANT TRUNCATE' not in schema
    assert 'UNIQUE(intent_id,due)' in schema and 'UNIQUE(offer_id,request_id)' in schema
    assert "WHERE state='paid'" in schema
