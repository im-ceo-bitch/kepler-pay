"""Test the build-control plane without claiming Rust has executed."""
import importlib.util
import json
from pathlib import Path
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'
spec = importlib.util.spec_from_file_location('rust_build_gate', ROOT / 'ci/build_gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def fixture(tmp_path):
    (tmp_path / 'rust-toolchain.toml').write_text('[toolchain]\nchannel="1.93.1"\n')
    return tmp_path / 'report.json'


def test_plan_keeps_lock_and_requires_all_pg_tests():
    plan = gate.command_plan('1.93.1', True)
    assert [s for s, _, _ in plan] == ['check', 'unit', 'pg-native_runtime_pg', 'pg-http_contract', 'pg-r02_pg', 'pg-r06_runtime_pg', 'pg-lab_http_pg', 'pg-native_ledger_pg', 'pg-native_bank_pg', 'pg-native_payment_pg', 'pg-native_business_pg', 'pg-native_security_pg', 'release']
    assert all('--locked' in cmd and cmd[1] == '+1.93.1' for _, cmd, _ in plan)
    assert all('--exact' in cmd and test in cmd for _, cmd, test in plan if test)


def test_missing_lock_fails_without_invoking_cargo(tmp_path, monkeypatch):
    report = fixture(tmp_path)
    def forbidden(*args, **kwargs):
        raise AssertionError('must not execute cargo')
    monkeypatch.setattr(gate.subprocess, 'run', forbidden)
    assert gate.run_gate(tmp_path, report_path=report) == 1
    assert 'Cargo.lock missing' in json.loads(report.read_text())['error']


def test_bootstrap_refuses_existing_lock(tmp_path):
    report = fixture(tmp_path)
    lock = tmp_path / 'Cargo.lock'
    lock.write_text('fixture')
    assert gate.run_gate(tmp_path, bootstrap=True, report_path=report) == 1
    assert lock.read_text() == 'fixture'


def test_bootstrap_is_candidate_only(tmp_path, monkeypatch):
    report = fixture(tmp_path)
    def fake(cmd, **kwargs):
        if cmd[-1] == '--version':
            return SimpleNamespace(returncode=0, stdout=f'{cmd[0]} 1.93.1 (fixture)\n')
        if cmd[-1] == 'generate-lockfile':
            (tmp_path / 'Cargo.lock').write_text('fixture, not a cargo lock')
        return SimpleNamespace(returncode=0, stdout='')
    monkeypatch.setattr(gate.subprocess, 'run', fake)
    assert gate.run_gate(tmp_path, bootstrap=True, report_path=report) == 0
    result = json.loads(report.read_text())
    assert result['status'] == 'candidate_pass' and result['cutover_allowed'] is False
    assert result['lock_sha256'] == gate.digest(tmp_path / 'Cargo.lock')


def test_detects_lock_change_and_stops(tmp_path, monkeypatch):
    report = fixture(tmp_path)
    lock = tmp_path / 'Cargo.lock'
    lock.write_text('fixture')
    calls = []
    def fake(cmd, **kwargs):
        calls.append(cmd)
        if cmd[-1] == '--version':
            return SimpleNamespace(returncode=0, stdout=f'{cmd[0]} 1.93.1 (fixture)\n')
        lock.write_text('changed')
        return SimpleNamespace(returncode=0, stdout='')
    monkeypatch.setattr(gate.subprocess, 'run', fake)
    assert gate.run_gate(tmp_path, report_path=report) == 1
    assert len(calls) == 3
    assert 'unexpectedly changed' in json.loads(report.read_text())['error']


def test_does_not_accept_filtered_out_pg_test():
    assert not gate.check_test_output('test result: ok. 0 passed; 0 failed; 0 ignored', 'required')
    assert gate.check_test_output('test required ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 2 filtered out', 'required')


def test_pg_requires_all_dsns_before_build(tmp_path, monkeypatch):
    report = fixture(tmp_path)
    for _, _, _, key in gate.PG_TESTS:
        monkeypatch.delenv(key, raising=False)
    assert gate.run_gate(tmp_path, postgres=True, report_path=report) == 1
    assert 'missing disposable PostgreSQL DSN' in json.loads(report.read_text())['error']
