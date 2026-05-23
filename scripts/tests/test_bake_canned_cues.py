"""Tests for scripts/bake-canned.sh — verify the embedded parser skips [cues].

The bake script renders manifest entries through Piper. Non-speech assets
(boop.wav) live under `[cues]` and would be destroyed if Piper-rendered from
the documentation string. Rather than invoke podman+Piper just to assert
"this section is skipped", we extract the inline `python3 - <<'PY' ... PY`
parser block from the script and run it directly against a synthetic manifest.
"""
from __future__ import annotations

import io
import re
import subprocess
import sys
import textwrap
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
BAKE_SCRIPT = REPO_ROOT / "scripts" / "bake-canned.sh"


def _extract_phrase_parser() -> str:
    """Return the python heredoc that emits phrase rows for Piper rendering."""
    text = BAKE_SCRIPT.read_text()
    # Match the FIRST python3 heredoc — that's the manifest-walker.
    m = re.search(r"python3 - \"\$MANIFEST\"[^\n]*<<'PY'\n(.*?)\nPY\n", text, re.DOTALL)
    assert m is not None, "could not locate manifest parser heredoc in bake-canned.sh"
    return m.group(1)


def test_phrase_parser_skips_cues_section(tmp_path):
    manifest = tmp_path / "manifest.toml"
    manifest.write_text(
        textwrap.dedent(
            """
            [cues]
            boop = "Boop."
            tick = "Tick."

            [acks]
            right_you_are = "Right you are."

            [playback]
            stopped = "Stopped."
            """
        ).strip()
        + "\n"
    )

    script = _extract_phrase_parser()
    result = subprocess.run(
        [sys.executable, "-", str(manifest)],
        input=script,
        capture_output=True,
        text=True,
        check=True,
    )

    ids = {line.split("\t", 1)[0] for line in result.stdout.splitlines() if line}
    assert "right_you_are" in ids
    assert "stopped" in ids
    assert "boop" not in ids, (
        f"bake script must not enumerate [cues] entries for Piper rendering; "
        f"got ids={sorted(ids)}"
    )
    assert "tick" not in ids, (
        f"bake script must not enumerate [cues] entries for Piper rendering; "
        f"got ids={sorted(ids)}"
    )
    # The skip should be announced on stderr so operators can audit `make canned` output.
    assert "[cues]" in result.stderr or "cues" in result.stderr
