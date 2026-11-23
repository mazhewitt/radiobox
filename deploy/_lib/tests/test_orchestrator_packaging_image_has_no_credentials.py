"""orchestrator-packaging: the orchestrator image carries no credentials.

Static proof (no build, no playbook run, per deploy/TESTING.md):
  - the runtime stage of crates/radiobox-orchestrator/Containerfile copies in
    only the binaries and the picker weights, and nothing it copies, writes or
    names is an env file;
  - the ignore file the real `podman build` uses excludes `.env` / `*.env`
    from the build context;
  - the env_rendering role renders /etc/radiobox/orchestrator.env as
    root:root 0640, and the runtime stage sets no USER, so the orchestrator
    runs as root and has group (and owner) read access.
"""
import re
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
CONTAINERFILE = REPO / "crates/radiobox-orchestrator/Containerfile"
IGNOREFILE = REPO / "crates/radiobox-orchestrator/.dockerignore"
IMAGE_DELIVERY = REPO / "deploy/ansible/roles/image_delivery/tasks/main.yml"
ENV_TASKS = REPO / "deploy/ansible/roles/env_rendering/tasks/main.yml"
GROUP_VARS = REPO / "deploy/ansible/inventory/group_vars/all.yml"

ENV_NAME = re.compile(r"(^|/)(\.env|[^/\s]*\.env)(\s|$|/)")


def runtime_stage(text: str) -> list[str]:
    """Instruction lines of the last FROM stage, comments dropped, continuations joined."""
    stages = re.split(r"(?m)^FROM\s", text)
    body = stages[-1].replace("\\\n", " ")
    return [l.strip() for l in body.splitlines()[1:] if l.strip() and not l.strip().startswith("#")]


class ImageContentsTest(unittest.TestCase):
    # spec: orchestrator-packaging/image-does-not-contain-orchestrator-credentials
    def test_runtime_stage_copies_only_binaries_and_weights(self):
        lines = runtime_stage(CONTAINERFILE.read_text())
        copies = [l for l in lines if re.match(r"(COPY|ADD)\s", l)]
        sources = sorted(l.split()[-2] for l in copies)
        self.assertEqual(sources, [
            "/workspace/target/release/mock-spotify",
            "/workspace/target/release/radiobox",
            "crates/radiobox-orchestrator/data/picker_weights.json",
        ])
        for line in lines:
            self.assertIsNone(ENV_NAME.search(line), f"runtime stage names an env file: {line}")
            self.assertFalse(line.startswith("ENV ") and re.search(r"(?i)key|token|secret|password", line),
                             f"runtime stage bakes a credential: {line}")

    # spec: orchestrator-packaging/image-does-not-contain-orchestrator-credentials
    def test_build_uses_ignorefile_that_excludes_env_files(self):
        self.assertIn("--ignorefile crates/radiobox-orchestrator/.dockerignore", IMAGE_DELIVERY.read_text())
        patterns = {l.strip() for l in IGNOREFILE.read_text().splitlines()}
        self.assertIn(".env", patterns)
        self.assertIn("*.env", patterns)


class EnvFilePermissionsTest(unittest.TestCase):
    # spec: orchestrator-packaging/image-does-not-contain-orchestrator-credentials
    def test_orchestrator_env_is_root_owned_0640(self):
        blocks = re.split(r"(?m)^- name: ", ENV_TASKS.read_text())
        rendered = [b for b in blocks if "ansible.builtin.template:" in b
                    and re.search(r"(?m)^\s+dest: .*/orchestrator\.env\"?\s*$", b)]
        self.assertEqual(len(rendered), 1)
        task = dict(re.findall(r"(?m)^\s{4}(\w+):\s*\"?([^\"\n]*)\"?\s*$", rendered[0]))
        self.assertEqual(task["dest"], "{{ radiobox_env_dir }}/orchestrator.env")
        self.assertRegex(GROUP_VARS.read_text(), r'(?m)^radiobox_env_dir: "/etc/radiobox"\s*$')
        self.assertEqual(task["owner"], "root")
        self.assertEqual(task["group"], "root")
        self.assertEqual(task["mode"], "0640")

    # spec: orchestrator-packaging/image-does-not-contain-orchestrator-credentials
    def test_orchestrator_runtime_user_is_root_so_group_root_grants_access(self):
        lines = runtime_stage(CONTAINERFILE.read_text())
        self.assertEqual([l for l in lines if l.startswith("USER ")], [])


if __name__ == "__main__":
    unittest.main()
