import json
from pathlib import Path
from tools.rust_r02_vectors import run


def test_rust_r02_vector_matches_python_reference():
    path = Path(__file__).resolve().parents[1] / 'infrastructure/rust/crates/domain/tests/fixtures/python_r02.json'
    assert json.loads(path.read_text()) == run()
