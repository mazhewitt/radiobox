"""Run from repo root: python3 -m unittest deploy._lib.tests.test_browser_control_resolver_restart_via_systemd

Static check of the deployment automation: the resolver is (re)started only
through the Quadlet-managed radiobox-resolver.service, never by a nohup-spawned
`node index.js` that would escape the unit's control group. Dependency-free
(no pyyaml/jinja2), per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE = REPO_ROOT / "deploy/ansible"
RESOLVER_QUADLET = (
    ANSIBLE / "roles/quadlet_install/templates/radiobox-resolver.container.j2"
)


def deploy_automation_files() -> list[Path]:
    """Every file that drives a deploy: playbooks, role tasks/handlers/templates,
    every deploy shell script at any depth (deploy/fusion/deploy.sh, which
    `make deploy-vm` runs, and the deploy/lib/*.sh it sources), and the Makefile.
    Test fixtures under */tests/* are not deploy automation."""
    files = [p for p in ANSIBLE.rglob("*") if p.is_file() and p.suffix in {".yml", ".yaml", ".j2"}]
    files += [
        p for p in (REPO_ROOT / "deploy").rglob("*.sh")
        if p.is_file() and "tests" not in p.relative_to(REPO_ROOT).parts
    ]
    files.append(REPO_ROOT / "Makefile")
    return files


def yaml_blocks(path: Path) -> list[str]:
    """Split a task/handler file into its top-level `- name:` blocks."""
    return re.split(r"(?m)^- ", path.read_text())[1:]


class ResolverRestartedOnlyViaSystemd(unittest.TestCase):
    # spec: browser-control/deploy-script-never-starts-the-service-outside-systemd
    def test_deploy_restarts_resolver_only_via_quadlet_unit_and_never_nohup(self) -> None:
        self.assertTrue(RESOLVER_QUADLET.is_file(), "resolver must be a Quadlet unit")

        # THEN: every task/handler acting on the resolver goes through systemd.
        resolver_blocks = []
        for path in ANSIBLE.glob("roles/*/*/main.yml"):
            if path.parent.name not in {"tasks", "handlers"}:
                continue
            for block in yaml_blocks(path):
                if re.search(r"(?m)^\s+name:\s*radiobox-resolver\s*$", block):
                    resolver_blocks.append((path, block))
        restarts = [b for b in resolver_blocks if re.search(r"state:\s*(restarted|started)", b[1])]
        self.assertTrue(restarts, "deploy must (re)start radiobox-resolver somewhere")
        for path, block in restarts:
            self.assertIn("ansible.builtin.systemd_service:", block, f"{path}: {block}")

        # AND: no nohup / bare `node index.js` fallback anywhere in deploy automation.
        scanned = deploy_automation_files()
        for script in ("deploy/fusion/deploy.sh", "deploy/lib/vm_selfheal.sh", "deploy/lib/remote.sh"):
            self.assertIn(REPO_ROOT / script, scanned, f"{script} must be scanned")
        for path in scanned:
            text = path.read_text(errors="replace")
            for pattern in (r"\bnohup\b", r"\bnode\s+(\S*/)?index\.js\b"):
                hit = re.search(pattern, text)
                self.assertIsNone(hit, f"{path}: {hit and hit.group(0)!r}")


if __name__ == "__main__":
    unittest.main()
