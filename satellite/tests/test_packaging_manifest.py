"""Guard: every top-level module in src/ must be declared in py-modules.

The satellite ships as a real install in the container (the
`radiobox-wakeword` wheel), which only includes the modules listed under
`[tool.setuptools] py-modules`. The unit tests, by contrast, import straight
from `src/` where every file is present — so a module added to `src/` but
forgotten in `py-modules` passes every local test yet crashes the container
at import time with `ModuleNotFoundError`.

This happened: `turn_policy.py` was added without updating `py-modules`, and
the wakeword service crash-looped on deploy. This test fails fast, locally,
on that exact omission.
"""
import tomllib
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"
PYPROJECT = Path(__file__).resolve().parents[1] / "pyproject.toml"


def test_all_src_modules_are_declared_in_py_modules():
    declared = set(
        tomllib.loads(PYPROJECT.read_text())["tool"]["setuptools"]["py-modules"]
    )
    on_disk = {
        p.stem
        for p in SRC.glob("*.py")
        if p.stem != "__init__"
    }
    missing = on_disk - declared
    assert not missing, (
        f"src/ modules missing from [tool.setuptools] py-modules: {sorted(missing)}. "
        f"Add them or the container install will crash at import "
        f"(declared={sorted(declared)}, on_disk={sorted(on_disk)})."
    )
