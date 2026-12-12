"""Static migration inventory. Never grants authority to move financial traffic."""
import ast
import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def inventory(root=ROOT):
    root = Path(root)
    def literal(node, names):
        if isinstance(node, ast.Constant) and isinstance(node.value, str):
            return node.value
        if isinstance(node, ast.Name):
            return names.get(node.id)
        if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Add):
            left, right = literal(node.left, names), literal(node.right, names)
            if left is not None and right is not None:
                return left + right
        return None

    routes = set()
    for api in (root / 'spyderpay_core').rglob('*.py'):
        tree = ast.parse(api.read_text())
        names = {}
        for stmt in tree.body:
            if isinstance(stmt, ast.Assign):
                value = literal(stmt.value, names)
                for target in stmt.targets:
                    if isinstance(target, ast.Name) and value is not None:
                        names[target.id] = value
        for node in ast.walk(tree):
            if not isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
                continue
            for dec in node.decorator_list:
                if isinstance(dec, ast.Call) and isinstance(dec.func, ast.Attribute) and dec.func.attr in {'get', 'post', 'put', 'patch', 'delete'} and dec.args:
                    route = literal(dec.args[0], names)
                    if route is not None and route.startswith('/v3/'):
                        routes.add((dec.func.attr.upper(), route))
    rust = root / 'infrastructure/rust/crates'
    rust_routes = set()
    for path in rust.rglob('src/*.rs'):
        rust_routes.update((verb.upper(), route) for route, verb in re.findall(r'\.route\(\s*"([^"]+)"\s*,\s*(get|post|put|patch|delete)\(', path.read_text()))
        # Same path can admit both GET and POST in an Axum MethodRouter.
        for route, chain in re.findall(r'\.route\(\s*"([^"]+)"\s*,\s*((?:get|post|put|patch|delete)\(\w+\)(?:\.(?:get|post|put|patch|delete)\(\w+\))+)', path.read_text()):
            rust_routes.update((verb.upper(), route) for verb in re.findall(r'(get|post|put|patch|delete)\(', chain))
    missing = sorted(routes - rust_routes)
    def lines(paths):
        return sum(len(p.read_text().splitlines()) for p in paths)
    py_lines = lines((root / 'spyderpay_core').rglob('*.py'))
    rs_lines = lines(p for p in rust.rglob('*.rs') if 'src' in p.relative_to(rust).parts)
    return {
        'method': 'static route literals/constant prefixes and physical server source lines; excludes tests, SDK, SQL, and tools; not behavioral parity',
        'python_v3_routes': len(routes), 'rust_lab_routes': sorted(rust_routes),
        'rust_matching_v3_routes': len(routes & rust_routes),
        'unmatched_v3_routes': missing,
        'python_server_lines': py_lines, 'rust_server_lines': rs_lines,
        'rust_source_share_percent': round(100 * rs_lines / (rs_lines + py_lines), 2) if rs_lines + py_lines else 0,
        'rust_compilation_verified_by_inventory': False,
        'runtime_cutover_allowed': False, 'real_money': False,
        'outstanding': ['locked Rust CI with PostgreSQL', 'v3 request/response and authorization parity', 'real OIDC and KYC/AML', 'wallet funding and partner API', 'external bank sandbox acceptance', 'reconciled migration and rollback drill', 'independent security review'],
    }


if __name__ == '__main__':
    print(json.dumps(inventory(), ensure_ascii=False, indent=2))
