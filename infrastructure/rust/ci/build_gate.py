#!/usr/bin/env python3
"""Native Foundation build gate. No production access or automatic lockfile regeneration."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PG_TESTS = (
    ("spyderpay-api", "native_runtime_pg", "native_runtime_http_and_shared_ledger", "SPYDERPAY_RUST_NATIVE_RUNTIME_DSN"),
    ("spyderpay-api", "http_contract", "live_postgres_v9_probe_is_ready_but_payments_remain_disabled", "SPYDERPAY_RUST_PG_DSN"),
    ("spyderpay-storage", "r02_pg", "atomic_replay_duplicate_recovery_and_concurrency", "SPYDERPAY_RUST_LAB_DSN"),
    ("spyderpay-storage", "r06_runtime_pg", "durable_payments_worker_conflict_recovery_and_otp", "SPYDERPAY_RUST_RUNTIME_DSN"),
    ("spyderpay-api", "lab_http_pg", "local_http_boundary_and_persistence", "SPYDERPAY_RUST_HTTP_DSN"),
    ("spyderpay-storage", "native_ledger_pg", "python_rust_shared_schema_transfer_parity", "SPYDERPAY_RUST_NATIVE_LEDGER_DSN"),
    ("spyderpay-storage", "native_bank_pg", "native_card_p2p_recovery_and_ledger", "SPYDERPAY_RUST_NATIVE_BANK_DSN"),
    ("spyderpay-storage", "native_payment_pg", "native_payment_refund_and_autopay", "SPYDERPAY_RUST_NATIVE_PAYMENT_DSN"),
    ("spyderpay-storage", "native_business_pg", "native_services_business_and_partner_events", "SPYDERPAY_RUST_NATIVE_BUSINESS_DSN"),
    ("spyderpay-storage", "native_security_pg", "native_security_session_compliance_and_velocity", "SPYDERPAY_RUST_NATIVE_SECURITY_DSN"),
)

def command_plan(channel, postgres=False):
    cargo = ["cargo", "+" + channel]
    plan = [
        ("check", cargo + ["check", "--workspace", "--all-targets", "--locked"], None),
        ("unit", cargo + ["test", "--workspace", "--locked"], None),
    ]
    if postgres:
        for package, target, test, _ in PG_TESTS:
            plan.append(("pg-" + target, cargo + ["test", "--locked", "-p", package, "--test", target, "--", "--ignored", "--exact", test], test))
    plan.append(("release", cargo + ["build", "--workspace", "--release", "--locked"], None))
    return plan

def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()

def source_digest(root):
    """Deterministic hash of Rust source, manifests, fixtures and CI inputs."""
    h = hashlib.sha256()
    for path in sorted(root.rglob('*')):
        rel = path.relative_to(root)
        if not path.is_file() or any(part in {'target', '.git', '__pycache__'} for part in rel.parts) or path.name == 'Cargo.lock':
            continue
        if path.suffix not in {'.rs', '.toml', '.json', '.sql', '.py', '.example'}:
            continue
        h.update(rel.as_posix().encode() + b'\0' + bytes.fromhex(digest(path)))
    return h.hexdigest()


def check_test_output(output, test):
    return re.search(r"(?m)^test " + re.escape(test) + r" \.\.\. ok\s*$", output) is not None and re.search(r"test result: ok\. 1 passed; 0 failed; 0 ignored", output) is not None

def run_gate(root, *, bootstrap=False, postgres=False, report_path=None):
    channel = tomllib.loads((root / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    lock = root / "Cargo.lock"
    report = {"toolchain": channel, "bootstrap": bootstrap, "postgres_requested": postgres, "steps": [], "status": "failed", "lock_sha256": None, "error": None, "cutover_allowed": False, "source_sha256": source_digest(root), "commit": os.environ.get("GITHUB_SHA"), "required_pg_tests": [t for _, _, t, _ in PG_TESTS]}
    def run(stage, args, test=None):
        print(f":: {stage}", flush=True)
        proc = subprocess.run(args, cwd=root, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace", timeout=1200, env={**os.environ, "CARGO_TERM_COLOR": "never"})
        print(proc.stdout, end="", flush=True)
        ok = proc.returncode == 0 and (test is None or check_test_output(proc.stdout, test))
        report["steps"].append({"stage": stage, "exit_code": proc.returncode, "passed": ok})
        if not ok:
            raise RuntimeError(f"{stage} failed (or expected test did not run)")
        return proc.stdout
    try:
        if postgres:
            missing = [v for _, _, _, v in PG_TESTS if not os.environ.get(v)]
            if missing:
                raise RuntimeError("missing disposable PostgreSQL DSN variables: " + ", ".join(missing))
        if bootstrap and lock.exists():
            raise RuntimeError("bootstrap refused: Cargo.lock already exists; use locked mode")
        if not bootstrap and not lock.is_file():
            raise RuntimeError("Cargo.lock missing: explicitly run --bootstrap-lock once, then commit the tested lockfile")
        for tool in ("cargo", "rustc"):
            version = run(tool + "-version", [tool, "+" + channel, "--version"])
            # Cargo can retain the previous patch version in a Rust patch release.
            valid = version.startswith(f"rustc {channel} ") if tool == "rustc" else re.match(r"^cargo " + re.escape(channel.rsplit(".", 1)[0]) + r"\.\d+ ", version)
            if not valid:
                raise RuntimeError(f"unexpected {tool} version")
        if bootstrap:
            run("resolve-lock", ["cargo", "+" + channel, "generate-lockfile"])
        report["lock_sha256"] = digest(lock)
        for stage, command, expected in command_plan(channel, postgres):
            run(stage, command, expected)
            if source_digest(root) != report["source_sha256"]:
                raise RuntimeError("Rust source unexpectedly changed")
            if digest(lock) != report["lock_sha256"]:
                raise RuntimeError("Cargo.lock unexpectedly changed")
        # Execute the actual optimized binaries without credentials. The fake
        # subprocess fixtures test control flow only, not the release binaries.
        run("release-smoke", [sys.executable, str(root / "ci/smoke.py"), "--root", str(root)])
        if source_digest(root) != report["source_sha256"] or digest(lock) != report["lock_sha256"]:
            raise RuntimeError("source or lock changed during release smoke")
        report["status"] = "candidate_pass" if bootstrap else ("locked_with_pg_pass" if postgres else "locked_local_pass")
        return 0
    except (OSError, RuntimeError, subprocess.SubprocessError) as exc:
        report["error"] = str(exc)
        print(f"Build gate failed: {exc}", file=sys.stderr)
        return 1
    finally:
        if report_path:
            report_path.parent.mkdir(parents=True, exist_ok=True)
            report_path.write_text(json.dumps(report, indent=2) + "\n")

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bootstrap-lock", action="store_true", help="Only when Cargo.lock is absent; candidate, not promotion")
    parser.add_argument("--postgres", action="store_true", help="Run all required isolated PostgreSQL tests; requires freshly initialized disposable databases")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    return run_gate(ROOT, bootstrap=args.bootstrap_lock, postgres=args.postgres, report_path=args.report)

if __name__ == "__main__":
    raise SystemExit(main())
