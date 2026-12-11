import importlib.util
import re
from pathlib import Path
from tools.native_release_status import status

ROOT = Path(__file__).resolve().parents[1]
RUST = ROOT / 'infrastructure/rust'


def test_final_candidate_stays_closed():
    result = status(ROOT)
    assert not result['rust_share_target_met']
    assert result['unmatched_v3_routes']
    for field in ('matching_locked_build_report', 'v3_behavioral_parity_verified', 'python_runtime_removed', 'real_money', 'cutover_allowed', 'release_1_0_allowed'):
        assert result[field] is False


def test_forged_pass_is_not_acceptance():
    result = status(ROOT, {'status': 'locked_with_pg_pass', 'bootstrap': False, 'postgres_requested': True, 'steps': []})
    assert not result['matching_locked_build_report']
    assert not result['release_1_0_allowed']


def test_bounded_runtime_admission():
    src = (RUST/'crates/api/src/native_api.rs').read_text()
    assert re.search(r'let _read_permit\s*=', src)
    revoke = src.split('async fn revoke(',1)[1].split('async fn fallback',1)[0]
    assert 'try_acquire_owned' in revoke and 'tokio::spawn' in revoke
    assert 'exhausted_slots_reject_reads_without_database_access' in src


def test_ci_reports_only_after_independent_fixture_checks():
    workflow = (RUST/'ci/rust-foundation.yml.example').read_text()
    assert workflow.index('native_runtime_fixture.py verify') < workflow.index('tools.native_release_status')
    assert 'native-release-status.json' in workflow
