"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_pi_deployment_image_cache_keep_bound

`radiobox_image_cache_keep` is the one knob that bounds both the tarball cache
(/var/cache/radiobox/images/) and the loaded podman image store. Setting it to
3 in group_vars (or via -e) must make every service keep at most 3 tarballs and
the image pruner keep 3 builds per repository, with nothing else in the role
reading it. Static over the role files (deploy/TESTING.md: never run a
playbook); the image pruner's selection is exercised through its --select mode.
"""

from __future__ import annotations

import json
import re
import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"
ROLE_DIR = REPO_ROOT / "deploy/ansible/roles/image_delivery"
HANDLERS = ROLE_DIR / "handlers/main.yml"
PRUNE_SCRIPT = ROLE_DIR / "files/radiobox-prune-images.sh"
# The image prune runs from a role loaded after quadlet_install, so it fires
# after the restarts that actually run.
IMAGE_PRUNE_HANDLERS = REPO_ROOT / "deploy/ansible/roles/service_lifecycle/handlers/main.yml"

SERVICES = [
    "chromium", "resolver", "orchestrator", "piper",
    "wakeword", "pipewire", "airplay", "whatsapp",
]

KEEP_EXPR = "radiobox_image_cache_keep | int"


def handler_blocks(text: str) -> list[str]:
    """Split a handlers file into its top-level `- name:` entries."""
    parts = re.split(r"(?m)^(?=- name: )", text)
    return [p for p in parts if p.startswith("- name: ")]


def decide_block(blocks: list[str], service: str) -> str:
    matches = [
        b for b in blocks
        if f'listen: "prune {service} tarballs"' in b and "set_fact" in b
    ]
    assert len(matches) == 1, f"{service}: expected one decide handler, got {len(matches)}"
    return matches[0]


def apply_decide(block: str, service: str, files: list[dict], keep: int) -> tuple[list[str], list[str]]:
    """Evaluate the decide handler's keep/remove slices for a given keep value.

    The expressions are asserted to have the exact sorted-then-sliced shape,
    so the Python slice below is what Jinja evaluates.
    """
    sorted_part = f"(_{service}_tarballs.files | sort(attribute='mtime', reverse=true))"
    tail = " | map(attribute='path') | list }}"
    keep_line = f'_{service}_keep: "{{{{ {sorted_part}[:{KEEP_EXPR}]{tail}"'
    remove_line = f'_{service}_remove: "{{{{ {sorted_part}[{KEEP_EXPR}:]{tail}"'
    assert keep_line in block, f"{service}: keep slice not bounded by {KEEP_EXPR}"
    assert remove_line in block, f"{service}: remove slice not bounded by {KEEP_EXPR}"
    ordered = sorted(files, key=lambda f: f["mtime"], reverse=True)
    return [f["path"] for f in ordered[:keep]], [f["path"] for f in ordered[keep:]]


def select(images: list[dict], keep: int) -> list[str]:
    result = subprocess.run(
        ["bash", str(PRUNE_SCRIPT), "--select"],
        input=json.dumps(images),
        capture_output=True,
        text=True,
        env={"PATH": "/usr/bin:/bin:/usr/local/bin", "RADIOBOX_IMAGE_KEEP": str(keep)},
        timeout=30,
    )
    assert result.returncode == 0, f"selector failed: {result.stderr!r}"
    return [line for line in result.stdout.splitlines() if line]


class RetentionBoundIsConfigurableTests(unittest.TestCase):
    # spec: pi-deployment/retention-bound-is-configurable
    def test_keep_value_bounds_tarball_cache_and_image_store(self):
        keep = 3

        # GIVEN: the knob is a plain group_vars value, so -e overrides it, and
        # the role carries no defaults/vars of its own that would shadow it.
        self.assertRegex(
            GROUP_VARS.read_text(),
            r"(?m)^radiobox_image_cache_keep:\s*\d+\s*$",
        )
        for sub in ("defaults", "vars"):
            for f in (ROLE_DIR / sub).glob("*.yml") if (ROLE_DIR / sub).is_dir() else []:
                self.assertNotIn("radiobox_image_cache_keep", f.read_text(), str(f))

        text = HANDLERS.read_text()
        blocks = handler_blocks(text)

        # THEN: every service retains at most `keep` tarballs, newest first,
        # and its delete step removes exactly the rest.
        for service in SERVICES:
            with self.subTest(service=service):
                load = [b for b in blocks if b.startswith(f"- name: load {service} image")]
                self.assertEqual(len(load), 1)
                self.assertIn(f'"prune {service} tarballs"', load[0])

                block = decide_block(blocks, service)
                files = [
                    {"path": f"/var/cache/radiobox/images/radiobox-{service}-{i}.tar", "mtime": i}
                    for i in range(1, 6)
                ]
                kept, removed = apply_decide(block, service, files, keep)
                self.assertEqual(len(kept), keep)
                self.assertEqual(kept, [f["path"] for f in files[::-1][:keep]])
                self.assertEqual(sorted(kept + removed), sorted(f["path"] for f in files))

                delete = [
                    b for b in blocks
                    if f'listen: "prune {service} tarballs"' in b and "state: absent" in b
                ]
                self.assertEqual(len(delete), 1)
                self.assertIn(f'loop: "{{{{ _{service}_remove }}}}"', delete[0])

        # AND: the same value bounds the loaded image store.
        prune_blocks = handler_blocks(IMAGE_PRUNE_HANDLERS.read_text())
        prune = [b for b in prune_blocks if 'listen: "prune podman images"' in b and "radiobox-prune-images.sh" in b]
        self.assertEqual(len(prune), 1)
        self.assertIn(f'RADIOBOX_IMAGE_KEEP: "{{{{ {KEEP_EXPR} }}}}"', prune[0])
        images = [
            {"Id": f"orch-{i}", "Names": [f"localhost/radiobox-orchestrator:{i}"], "Created": i}
            for i in range(1, 6)
        ]
        self.assertEqual(sorted(select(images, keep)), ["orch-1", "orch-2"])

        # AND: no other role behaviour reads the knob — only the eight decide
        # set_facts and the image prune environment.
        def code(block: str) -> str:
            return "\n".join(
                line for line in block.split("\n")[1:] if not line.lstrip().startswith("#")
            )

        readers = [b for b in blocks + prune_blocks if "radiobox_image_cache_keep" in code(b)]
        self.assertEqual(len(readers), len(SERVICES) + 1)
        for path in ROLE_DIR.rglob("*"):
            if path.is_file() and path != HANDLERS and path.suffix in (".yml", ".j2", ".sh"):
                self.assertNotIn("radiobox_image_cache_keep", path.read_text(), str(path))


if __name__ == "__main__":
    unittest.main()
