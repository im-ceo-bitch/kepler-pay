"""Fail-closed release inventory; a report is diagnostic, not an authorization."""
import argparse
import importlib.util
import json
from pathlib import Path
from tools.rust_migration_status import inventory

ROOT = Path(__file__).resolve().parents[1]


def status(root=ROOT, report=None):
    root = Path(root)
    rust = root / 'infrastructure/rust'
    spec = importlib.util.spec_from_file_location('native_release_build_gate', rust / 'ci/build_gate.py')
    gate = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(gate)
    inv = inventory(root)
    lock = rust / 'Cargo.lock'
    report = report if isinstance(report, dict) else {}
    channel = gate.tomllib.loads((rust / 'rust-toolchain.toml').read_text())['toolchain']['channel']
    expected = ['cargo-version', 'rustc-version'] + [stage for stage, _, _ in gate.command_plan(channel, True)] + ['release-smoke']
    steps = report.get('steps')
    steps_ok = isinstance(steps, list) and len(steps) == len(expected) and all(
        isinstance(s, dict) and s.get('stage') == stage and s.get('passed') is True and type(s.get('exit_code')) is int and s['exit_code'] == 0
        for s, stage in zip(steps, expected))
    # Checks report consistency only, not authenticity or independent fixture verification.
    matching = bool(lock.is_file() and report.get('status') == 'locked_with_pg_pass'
        and report.get('bootstrap') is False and report.get('postgres_requested') is True
        and report.get('toolchain') == channel and report.get('error') is None
        and report.get('source_sha256') == gate.source_digest(rust)
        and report.get('lock_sha256') == gate.digest(lock)
        and report.get('required_pg_tests') == [t for _, _, t, _ in gate.PG_TESTS]
        and steps_ok)
    return {
        'release': gate.tomllib.loads((rust / 'Cargo.toml').read_text())['workspace']['package']['version'], 'target': '1.0.0',
        'rust_server_source_share_percent': inv['rust_source_share_percent'],
        'rust_share_target_met': inv['rust_source_share_percent'] >= 95,
        'python_v3_routes': inv['python_v3_routes'],
        'rust_matching_v3_route_literals': inv['rust_matching_v3_routes'],
        'unmatched_v3_routes': inv['unmatched_v3_routes'],
        'matching_locked_build_report': matching,
        'report_authenticity_verified': False,
        'independent_fixture_verification_proven_by_report': False,
        'v3_behavioral_parity_verified': False,
        'python_runtime_removed': False,
        'real_money': False, 'cutover_allowed': False, 'release_1_0_allowed': False,
        'blockers': ['95% server source threshold', 'Rust locked build and ten PostgreSQL E2E scenarios', 'independent fixture verification', 'full v3 behavioral and authorization parity including MFA/OIDC', 'production data migration and rollback', 'external providers and security acceptance'],
        'method': 'Source inventory and report consistency only. No deployment or authority granted.',
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--report', type=Path)
    parser.add_argument('--require-release', action='store_true', help='Fail while the current candidate is not authorized as 1.0')
    args = parser.parse_args()
    try:
        report = json.loads(args.report.read_text()) if args.report else None
    except (OSError, ValueError) as exc:
        parser.error(f'build report unreadable: {exc}')
    result = status(report=report)
    print(json.dumps(result, indent=2, ensure_ascii=False))
    return int(args.require_release and not result['release_1_0_allowed'])


if __name__ == '__main__':
    raise SystemExit(main())
