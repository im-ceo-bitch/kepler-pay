"""Control-plane tests. These fixtures never claim to execute Rust binaries."""
import importlib.util
import re
from pathlib import Path
from types import SimpleNamespace
import pytest

ROOT = Path(__file__).resolve().parents[1] / 'infrastructure/rust'
spec = importlib.util.spec_from_file_location('native_smoke', ROOT / 'ci/smoke.py')
smoke = importlib.util.module_from_spec(spec)
spec.loader.exec_module(smoke)


def setup(root):
    (root / 'Cargo.toml').write_text('[workspace.package]\nversion="0.36.0"\n')
    target = root / 'target/release'
    target.mkdir(parents=True)
    for binary in smoke.BINARIES:
        (target / binary).touch()


def fake_ok(args, **kwargs):
    name = Path(args[0]).name
    if args[1:] == ['--version']:
        return SimpleNamespace(returncode=0, stdout=f'{name} 0.36.0 synthetic-only real-money=false\n', stderr='')
    return SimpleNamespace(returncode=1, stdout='', stderr='configuration missing')


def test_smoke_strips_credentials(tmp_path, monkeypatch):
    setup(tmp_path)
    monkeypatch.setenv('SPYDERPAY_RUST_RUNTIME_DSN', 'must-not-pass')
    monkeypatch.setenv('PGPASSWORD', 'must-not-pass')
    calls = []
    def runner(args, **kwargs):
        calls.append(args)
        assert 'SPYDERPAY_RUST_RUNTIME_DSN' not in kwargs['env']
        assert 'PGPASSWORD' not in kwargs['env']
        assert kwargs['timeout'] == 10
        return fake_ok(args, **kwargs)
    smoke.smoke(tmp_path, runner)
    assert len(calls) == 4


def test_smoke_missing_binary_fails(tmp_path):
    setup(tmp_path)
    (tmp_path / 'target/release/spyderpay-api').unlink()
    with pytest.raises(RuntimeError, match='missing release binary'):
        smoke.smoke(tmp_path, fake_ok)


def test_smoke_rejects_wrong_version(tmp_path):
    setup(tmp_path)
    def runner(args, **kwargs):
        result = fake_ok(args, **kwargs)
        result.stdout = result.stdout.replace('0.36.0', '0.35.0')
        return result
    with pytest.raises(RuntimeError, match='unexpected release identity'):
        smoke.smoke(tmp_path, runner)


def test_smoke_rejects_unconfigured_success(tmp_path):
    setup(tmp_path)
    def runner(args, **kwargs):
        result = fake_ok(args, **kwargs)
        result.returncode = 0
        return result
    with pytest.raises(RuntimeError, match='not rejected'):
        smoke.smoke(tmp_path, runner)


def test_shared_db_policy_is_used_by_all_stores():
    src = ROOT / 'crates/storage/src'
    assert re.search(r'Database::Probe\s*\.pool', (src / 'lib.rs').read_text())
    assert re.search(r'Database::Reference\s*\.pool', (src / 'lab.rs').read_text())
    assert 'database.pool' in (src / 'runtime.rs').read_text()
    assert 'Database::HttpTest' in (src / 'runtime.rs').read_text()
    assert 'PgConnectOptions::from_str' in (src / 'config.rs').read_text()
