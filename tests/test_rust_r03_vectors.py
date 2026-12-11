import json
from pathlib import Path
from tools.rust_r03_vectors import run


def test_rust_r03_vector_matches_python_reference():
    vector = Path(__file__).resolve().parents[1] / 'infrastructure/rust/crates/domain/tests/fixtures/python_r03.json'
    assert json.loads(vector.read_text()) == run()
