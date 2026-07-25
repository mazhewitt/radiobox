"""Guard: every top-level module in src/ must be declared in py-modules.

Same landmine as satellite/tests/test_packaging_manifest.py: unit tests
import straight from src/, so a module added there but forgotten in
[tool.setuptools] py-modules passes every local test yet is missing from
the installed package on the Mac Studio.
"""
import tomllib
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"
PYPROJECT = Path(__file__).resolve().parents[1] / "pyproject.toml"


def test_all_src_modules_are_declared_in_py_modules():
    declared = set(
        tomllib.loads(PYPROJECT.read_text())["tool"]["setuptools"]["py-modules"]
    )
    on_disk = {p.stem for p in SRC.glob("*.py") if p.stem != "__init__"}
    missing = on_disk - declared
    assert not missing, (
        f"src/ modules missing from [tool.setuptools] py-modules: {sorted(missing)}. "
        f"Add them or the Studio install will crash at import "
        f"(declared={sorted(declared)}, on_disk={sorted(on_disk)})."
    )
