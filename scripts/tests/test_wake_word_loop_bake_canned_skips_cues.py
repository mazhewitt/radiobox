"""wake-word-loop: the canned-phrase bake target leaves [cues] entries untouched.

Runs the real scripts/bake-canned.sh end to end against a copy of the repo
layout in a temp dir, with `podman` stubbed on PATH. The stub records every
`podman run` (one per Piper synthesis, with the phrase text on stdin) and
emits a minimal valid 16-bit PCM WAV, so the script's own validation passes.
"""
from __future__ import annotations

import os
import shutil
import struct
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
BAKE_SCRIPT = REPO_ROOT / "scripts" / "bake-canned.sh"

PODMAN_STUB = textwrap.dedent(
    """\
    #!/usr/bin/env bash
    # Test double for podman: `build` is a no-op; `run` records the phrase
    # text it was piped (one line per Piper invocation) and writes a WAV.
    if [[ "$1" == "run" ]]; then
      cat >> "$PODMAN_RUN_LOG"
      cat "$FAKE_WAV"
    fi
    exit 0
    """
)


def _pcm_wav(payload: bytes) -> bytes:
    data = payload
    header = b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVE"
    fmt = b"fmt " + struct.pack("<IHHIIHH", 16, 1, 1, 22050, 44100, 2, 16)
    return header + fmt + b"data" + struct.pack("<I", len(data)) + data


class BakeCannedLeavesCuesUntouched(unittest.TestCase):
    # spec: wake-word-loop/bake-target-leaves-cues-entries-untouched
    def test_bake_target_skips_piper_and_keeps_cue_wavs_for_cues_section(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "scripts").mkdir()
            shutil.copy2(BAKE_SCRIPT, root / "scripts" / "bake-canned.sh")
            (root / "tts").mkdir()
            (root / "tts" / "Containerfile").write_text("FROM scratch\n")
            canned = root / "sounds" / "canned"
            canned.mkdir(parents=True)
            (canned / "manifest.toml").write_text(
                textwrap.dedent(
                    """\
                    [cues]
                    boop = "Boop cue text."
                    tick = "Tick cue text."

                    [acks]
                    right_you_are = "Right you are."
                    """
                )
            )
            boop_bytes = _pcm_wav(b"\x01\x02" * 50)
            tick_bytes = _pcm_wav(b"\x03\x04" * 50)
            (canned / "boop.wav").write_bytes(boop_bytes)
            (canned / "tick.wav").write_bytes(tick_bytes)

            bin_dir = root / "bin"
            bin_dir.mkdir()
            stub = bin_dir / "podman"
            stub.write_text(PODMAN_STUB)
            stub.chmod(0o755)
            fake_wav = root / "fake.wav"
            fake_wav.write_bytes(_pcm_wav(b"\x00\x00" * 50))
            run_log = root / "podman-run.log"
            run_log.write_text("")

            env = dict(os.environ)
            env["PATH"] = f"{bin_dir}{os.pathsep}{env['PATH']}"
            env["PODMAN_RUN_LOG"] = str(run_log)
            env["FAKE_WAV"] = str(fake_wav)
            result = subprocess.run(
                ["bash", str(root / "scripts" / "bake-canned.sh")],
                env=env,
                capture_output=True,
                text=True,
                timeout=120,
            )
            self.assertEqual(result.returncode, 0, result.stderr)

            # THEN Piper is not invoked for any [cues] entry (the acks
            # entry proves the stub does see Piper invocations).
            piped = run_log.read_text().splitlines()
            self.assertEqual(piped, ["Right you are."])
            self.assertTrue((canned / "right_you_are.wav").exists())

            # AND the committed cue WAVs are not overwritten.
            self.assertEqual((canned / "boop.wav").read_bytes(), boop_bytes)
            self.assertEqual((canned / "tick.wav").read_bytes(), tick_bytes)

            # AND the skip of the [cues] section is logged.
            self.assertIn("skipping non-Piper section [cues]", result.stderr)


if __name__ == "__main__":
    unittest.main()
