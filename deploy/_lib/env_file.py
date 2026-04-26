"""Read and write .env-style key=value files.

Format matches the bash helpers being replaced (deploy/lib/remote.sh):
  - lines are KEY=VALUE; value is everything after the first '='
  - first matching line wins (mirrors the awk `exit` after first match)
  - quoting is not interpreted; values are stored raw
"""

from __future__ import annotations

from pathlib import Path


def read_value(path: Path | str, key: str) -> str | None:
    p = Path(path)
    if not p.exists():
        return None
    for line in p.read_text().splitlines():
        line_key, sep, value = line.partition("=")
        if sep and line_key == key:
            return value
    return None


def has_key(path: Path | str, key: str) -> bool:
    return read_value(path, key) is not None


def upsert_value(path: Path | str, key: str, value: str) -> None:
    """Replace the first `key=...` line, or append if absent."""
    p = Path(path)
    lines = p.read_text().splitlines() if p.exists() else []
    new_line = f"{key}={value}"
    for i, line in enumerate(lines):
        if line.startswith(f"{key}="):
            lines[i] = new_line
            break
    else:
        lines.append(new_line)
    p.write_text("\n".join(lines) + "\n")


def append_if_set(path: Path | str, key: str, value: str | None) -> bool:
    """Append `key=value` iff value is non-empty. Returns True if appended."""
    if value is None or value == "":
        return False
    with Path(path).open("a") as f:
        f.write(f"{key}={value}\n")
    return True
