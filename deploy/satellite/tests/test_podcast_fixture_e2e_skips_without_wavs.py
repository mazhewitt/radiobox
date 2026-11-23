"""The podcast play/stop fixture e2e skips cleanly when its WAV fixtures are absent.

The script is run from a copy of the repo tree that has no sounds/ directory,
so every required WAV is missing on this "laptop".  ssh/scp are replaced by
exported shell functions that fail loudly, so reaching the VM would show up.
"""
import os
import shutil
import subprocess
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
SCRIPT_NAME = "play-stop-podcast-fixture-e2e.sh"
WAV_NAMES = ("play-in-our-time.wav", "play-womens-hour.wav", "stop.wav")

_RUNNER = """
ssh() { echo "VM-TOUCHED ssh" >&2; return 97; }
scp() { echo "VM-TOUCHED scp" >&2; return 97; }
export -f ssh scp
exec bash "$1"
"""


def _stage_repo_without_wavs(tmp_path: Path) -> Path:
    root = tmp_path / "repo"
    shutil.copytree(REPO_ROOT / "deploy" / "lib", root / "deploy" / "lib")
    tests_dir = root / "deploy" / "satellite" / "tests"
    tests_dir.mkdir(parents=True)
    for name in (SCRIPT_NAME, "_e2e_lib.sh"):
        shutil.copy2(REPO_ROOT / "deploy" / "satellite" / "tests" / name, tests_dir / name)
    (root / "sounds").mkdir()
    return root


# spec: podcasts/utm-fixture-skips-when-wav-files-are-missing
def test_podcast_fixture_script_exits_zero_with_skip_message_when_wavs_missing(tmp_path):
    root = _stage_repo_without_wavs(tmp_path)
    script = root / "deploy" / "satellite" / "tests" / SCRIPT_NAME

    result = subprocess.run(
        ["bash", "-c", _RUNNER, "runner", str(script)],
        capture_output=True,
        text=True,
        timeout=60,
        cwd=root,
        env={**os.environ, "VM_HOST": "192.0.2.1", "VM_USER": "nobody", "VM_PORT": "22"},
    )

    output = result.stdout + result.stderr
    assert result.returncode == 0, output
    for wav in WAV_NAMES:
        assert f"skip: missing local fixture {root / 'sounds' / wav}" in result.stderr, output
    assert "VM-TOUCHED" not in output
    assert "FAIL" not in output.upper()
