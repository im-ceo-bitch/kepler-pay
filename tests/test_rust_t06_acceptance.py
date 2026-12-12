import importlib.util
import json
from pathlib import Path
from types import SimpleNamespace
from tools.rust_migration_status import inventory

ROOT = Path(__file__).resolve().parents[1]
spec = importlib.util.spec_from_file_location('gate_t06', ROOT / 'infrastructure/rust/ci/build_gate.py')
gate = importlib.util.module_from_spec(spec)
spec.loader.exec_module(gate)


def test_inventory_keeps_migration_closed():
    result = inventory(ROOT)
    assert result['python_v3_routes'] > 0
    assert ('POST', '/lab/v1/command') in result['rust_lab_routes']
    assert result['rust_matching_v3_routes'] == 30
    assert len(result['unmatched_v3_routes']) == result['python_v3_routes'] - result['rust_matching_v3_routes']
    assert result['runtime_cutover_allowed'] is False
    assert result['real_money'] is False
    assert 0 < result['rust_source_share_percent'] < 90


def test_http_is_required_and_separately_provisioned():
    assert ('spyderpay-api', 'lab_http_pg', 'local_http_boundary_and_persistence', 'SPYDERPAY_RUST_HTTP_DSN') in gate.PG_TESTS
    workflow = (ROOT / 'infrastructure/rust/ci/rust-foundation.yml.example').read_text()
    assert 'CREATE DATABASE spyderpay_rust_runtime_http' in workflow
    assert 'SPYDERPAY_RUST_HTTP_DSN:' in workflow
    test = (ROOT / 'infrastructure/rust/crates/api/tests/lab_http_pg.rs').read_text()
    assert 'RuntimeStore::local_http_test' in test and 'SPYDERPAY_RUST_HTTP_DSN' in test


def test_source_digest_excludes_build_output_and_detects_changes(tmp_path):
    src = tmp_path / 'lib.rs'
    src.write_text('fn main() {}')
    first = gate.source_digest(tmp_path)
    (tmp_path / 'target').mkdir()
    (tmp_path / 'target' / 'generated.rs').write_text('generated')
    (tmp_path / 'Cargo.lock').write_text('lock')
    assert first == gate.source_digest(tmp_path)
    src.write_text('fn main() { panic!(); }')
    assert first != gate.source_digest(tmp_path)


def test_gate_rejects_source_mutation(tmp_path, monkeypatch):
    (tmp_path / 'rust-toolchain.toml').write_text('[toolchain]\nchannel="1.93.1"\n')
    (tmp_path / 'Cargo.lock').write_text('fixture')
    src = tmp_path / 'lib.rs'
    src.write_text('original')
    def fake(cmd, **kwargs):
        if cmd[-1] == '--version':
            return SimpleNamespace(returncode=0, stdout=f'{cmd[0]} 1.93.1 (fixture)\n')
        src.write_text('changed')
        return SimpleNamespace(returncode=0, stdout='')
    monkeypatch.setattr(gate.subprocess, 'run', fake)
    report = tmp_path / 'report.json'
    assert gate.run_gate(tmp_path, report_path=report) == 1
    data = json.loads(report.read_text())
    assert data['error'] == 'Rust source unexpectedly changed'
    assert data['cutover_allowed'] is False
