"""Static acceptance wiring and independent Python catalogue contract, not Rust execution."""
import re
from pathlib import Path
from spyderpay_core.sandbox.service_schema import CATALOG

ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'
MODULE = ROOT/'crates/storage/src/native_ledger/bank/payment/business.rs'


def test_native_catalogue_matches_reference():
    text = MODULE.read_text()
    assert {code:(name,category) for code,name,category in re.findall(r'\(\s*"([a-z]+)"\s*,\s*"([^"\n]+)"\s*,\s*"([a-z]+)"\s*,?\s*\)', text)} == CATALOG


def test_business_acceptance_is_required_and_isolated():
    workflow = (ROOT/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_business_fixture.py seed') < workflow.index('build_gate.py') < workflow.index('native_business_fixture.py verify')
    assert 'SPYDERPAY_RUST_NATIVE_BUSINESS_DSN:' in workflow
    assert 'native_services_business_and_partner_events' in (ROOT/'ci/build_gate.py').read_text()
    assert not any('NativeBusiness' in p.read_text() for p in (ROOT/'crates/api/src').rglob('*.rs'))


def test_service_debt_is_derived_and_event_log_not_writable():
    schema = (ROOT/'ci/native_business.sql').read_text()
    assert 'CREATE VIEW sp_native_service_debt' in schema
    assert 'sp_native_pay_refunds' in schema and 'sp_native_pay_offers' in schema
    assert 'SECURITY DEFINER SET search_path=pg_catalog,public' in schema
    assert not any('sp_native_business_events' in line and not line.startswith('GRANT SELECT') for line in schema.splitlines() if line.startswith('GRANT '))
    payment = (MODULE.parent.parent/'payment.rs').read_text()
    assert payment.index('business::service_can_pay') < re.search(r'else if v\["cadence"\]\s*==\s*"once"\s*\{\s*let\s*\(j,\s*r\)', payment).start()
