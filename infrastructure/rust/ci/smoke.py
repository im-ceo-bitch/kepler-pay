#!/usr/bin/env python3
"""Exercise release binaries in an environment with no payment/DB credentials."""
import argparse
import os
from pathlib import Path
import subprocess
import tomllib

ROOT = Path(__file__).resolve().parents[1]
BINARIES = ('spyderpay-api', 'spyderpay-lab')


def smoke(root=ROOT, runner=subprocess.run):
    root = Path(root).resolve()
    version = tomllib.loads((root / 'Cargo.toml').read_text())['workspace']['package']['version']
    # Only pass operating-system search paths, not SPYDERPAY, PostgreSQL or other secrets.
    env = {k: os.environ[k] for k in ('PATH', 'SYSTEMROOT', 'WINDIR', 'LANG') if k in os.environ}
    for binary in BINARIES:
        path = root / 'target' / 'release' / (binary + ('.exe' if os.name == 'nt' else ''))
        if not path.is_file():
            raise RuntimeError(f'missing release binary: {binary}')
        def run(args):
            return runner([str(path), *args], cwd=root, env=env, capture_output=True, text=True, timeout=10)
        identity = run(['--version'])
        expected = f'{binary} {version} synthetic-only real-money=false'
        if identity.returncode != 0 or identity.stdout.strip() != expected or identity.stderr.strip():
            raise RuntimeError(f'{binary}: unexpected release identity')
        rejected = run([])
        if rejected.returncode == 0 or rejected.stdout.strip():
            raise RuntimeError(f'{binary}: launch without configuration was not rejected')
        print(f'{binary}: identity and missing-config refusal PASS')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=ROOT)
    args = parser.parse_args()
    smoke(args.root)


if __name__ == '__main__':
    main()
