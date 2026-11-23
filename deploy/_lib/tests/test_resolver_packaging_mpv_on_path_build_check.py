"""Guard: the resolver image build fails unless mpv is on PATH in the runtime stage.

Static checks only (deploy/TESTING.md): no playbook or podman build runs.

- The image-delivery role builds the full resolver/Containerfile (no `--target`),
  so its last stage is the image that ships.
- That runtime stage has a RUN step that executes `mpv --version`, chained with
  `&&` only, so a missing binary or a non-zero exit fails the build.
- The verification role (probe S7) runs `command -v mpv` inside the running
  resolver container and fails on a non-zero exit (no failed_when/ignore_errors).
"""

import re
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
CONTAINERFILE = REPO / "resolver" / "Containerfile"
IMAGE_DELIVERY = REPO / "deploy" / "ansible" / "roles" / "image_delivery" / "tasks" / "main.yml"
VERIFICATION = REPO / "deploy" / "ansible" / "roles" / "verification" / "tasks" / "main.yml"


def _logical_lines(text):
    """Join backslash continuations and drop comment lines."""
    lines, current = [], ""
    for raw in text.splitlines():
        stripped = raw.strip()
        if not current and (not stripped or stripped.startswith("#")):
            continue
        if stripped.endswith("\\"):
            current += stripped[:-1] + " "
            continue
        lines.append(current + stripped)
        current = ""
    if current:
        lines.append(current)
    return lines


def _stages(text):
    """Return [(from_line, [instructions])] per build stage."""
    stages = []
    for line in _logical_lines(text):
        if line.upper().startswith("FROM "):
            stages.append((line, []))
        elif stages:
            stages[-1][1].append(line)
    return stages


def _task_block(text, name):
    start = text.index(f"- name: {name}")
    end = text.find("\n- name:", start + 1)
    return text[start:] if end == -1 else text[start:end]


class ResolverImageBuildVerifiesMpvOnPath(unittest.TestCase):
    # spec: resolver-packaging/image-build-verifies-mpv-is-on-path
    def test_image_build_verifies_mpv_is_on_path(self):
        # WHEN the image-delivery tasks build the resolver image ...
        delivery = IMAGE_DELIVERY.read_text()
        build = _task_block(delivery, "Build resolver image (arm64)")
        self.assertIn("podman build", build)
        self.assertIn("-f resolver/Containerfile", build)
        self.assertNotIn("--target", build, "build must ship the last (runtime) stage")

        # THEN a build step in the runtime stage runs `mpv --version` ...
        stages = _stages(CONTAINERFILE.read_text())
        self.assertGreaterEqual(len(stages), 2)
        runtime_from, runtime = stages[-1]
        self.assertRegex(runtime_from, r"\bAS\s+runtime\b")
        self.assertFalse(
            any(i.upper().startswith("SHELL") for i in runtime),
            "a SHELL override could swallow a failing check",
        )
        checks = [i for i in runtime if i.upper().startswith("RUN ") and "mpv --version" in i]
        self.assertEqual(len(checks), 1, f"runtime stage RUN with mpv --version: {runtime}")

        # AND the build fails when mpv is missing or exits non-zero: the
        # check is joined by && only, never masked by ||, ; or a trailing true.
        command = checks[0][4:]
        self.assertNotIn("||", command)
        self.assertNotIn(";", command)
        self.assertNotRegex(command, r"\btrue\b")
        self.assertTrue(command.strip().startswith("mpv --version"))
        for part in command.split("&&")[1:]:
            self.assertTrue(part.strip(), "empty && segment")

        # AND the resulting image runs `command -v mpv` to a non-empty path.
        probe = _task_block(VERIFICATION.read_text(), "Check mpv is present in the resolver container")
        self.assertRegex(probe, r"podman exec radiobox-resolver sh -lc 'command -v mpv'")
        self.assertNotIn("failed_when", probe)
        self.assertNotIn("ignore_errors", probe)
        self.assertNotRegex(probe, re.compile(r"\|\|\s*true"))


if __name__ == "__main__":
    unittest.main()
