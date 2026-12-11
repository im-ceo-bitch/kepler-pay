import json
from pathlib import Path
from tools.rust_r04_vectors import run


def test_rust_r04_vector_matches_python_reference():
    path = Path(__file__).resolve().parents[1] / 'infrastructure/rust/crates/domain/tests/fixtures/python_r04.json'
    assert json.loads(path.read_text()) == run()
