"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_pi_deployment_idempotent_deploy_no_prune

A second `make deploy-pi` against an unchanged working tree must report
changed=0 for the image_delivery role, fire no `prune <service> tarballs`
handler, and leave /var/cache/radiobox/images/ byte-identical.

Precondition: the tree is CLEAN (committed). A dirty tree gets a fresh
`-dirty-<epoch>` tag on every run (tasks/main.yml "Compute deploy epoch"),
so an unchanged-but-dirty tree does re-ship, reload and prune by design.

Static over the role files (deploy/TESTING.md: never run a playbook). The
proof is the wiring that makes a re-run a no-op:
  * every task in the role is of a kind that reports `ok` on a re-run with
    the same inputs (checksummed copy, directory ensure, `creates:`-guarded
    or `changed_when: false` commands, facts/debug/stat);
  * the prune handlers are reachable only through the load handlers, which
    are notified only by the checksummed archive copies, so an unchanged
    tarball notifies nothing;
  * nothing outside a prune handler removes or rewrites a file in the cache.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ANSIBLE_DIR = REPO_ROOT / "deploy/ansible"
ROLE_DIR = ANSIBLE_DIR / "roles/image_delivery"
TASKS = ROLE_DIR / "tasks/main.yml"
HANDLERS = ROLE_DIR / "handlers/main.yml"
CACHE_DIR = "/var/cache/radiobox/images"

SERVICES = [
    "chromium", "resolver", "orchestrator", "piper",
    "wakeword", "pipewire", "airplay", "whatsapp",
]

# Modules that never report `changed` on their own.
NEVER_CHANGED = {"include_vars", "set_fact", "debug", "assert"}


def top_level_blocks(text: str) -> list[str]:
    parts = re.split(r"(?m)^(?=- name: )", text)
    return [p for p in parts if p.startswith("- name: ")]


def modules_in(block: str) -> list[str]:
    return re.findall(r"(?m)^\s*(?:ansible\.builtin\.|containers\.podman\.)(\w+):", block)


def block_name(block: str) -> str:
    return block.splitlines()[0][len("- name: "):]


def notifiers_of(event: str) -> list[Path]:
    """Every yml file under deploy/ansible that notifies `event`."""
    pattern = re.compile(rf'notify:\s*"{re.escape(event)}"|^\s*-\s*"{re.escape(event)}"\s*$', re.M)
    return [p for p in ANSIBLE_DIR.rglob("*.yml") if pattern.search(p.read_text())]


class IdempotentDeployDoesNotPrune(unittest.TestCase):
    # spec: pi-deployment/idempotent-deploy-does-not-prune
    def test_unchanged_tree_redeploy_changes_nothing_and_prunes_nothing(self) -> None:
        tasks = top_level_blocks(TASKS.read_text())
        handlers = top_level_blocks(HANDLERS.read_text())
        self.assertGreater(len(tasks), 20)

        # THEN changed=0 for image_delivery: every task is a re-run no-op.
        for block in tasks:
            name = block_name(block)
            for module in modules_in(block):
                with self.subTest(task=name, module=module):
                    if module in NEVER_CHANGED:
                        continue
                    if module in ("stat", "command"):
                        self.assertTrue(
                            "changed_when: false" in block or re.search(r"(?m)^\s+creates: ", block),
                            f"{name}: {module} would report changed on every run",
                        )
                    elif module == "file":
                        self.assertIn("state: directory", block, name)
                    elif module == "copy":
                        # Default copy compares checksums; force/remote_src
                        # or inline content would defeat that.
                        self.assertNotRegex(block, r"(?m)^\s+(force|remote_src|content):", name)
                        self.assertRegex(block, r"(?m)^\s+src: ", name)
                    elif module == "podman_image":
                        # Pull is a no-op when the image is already present.
                        self.assertNotRegex(block, r"(?m)^\s+force: ", name)
                    else:
                        self.fail(f"{name}: module {module} not known to be idempotent")

        # Image tags only gain a per-deploy suffix when the tree is dirty, so
        # an unchanged tree reuses the same tarball filenames.
        revs = next(b for b in tasks if block_name(b) == "Set per-service source revs")
        for line in revs.splitlines():
            if "_deploy_epoch" in line:
                self.assertRegex(line, r"if _service_rev_map\['\w+'\]\.dirty else ''", line)

        # The tarball filenames come from <svc>_image_tag in group_vars: each
        # template may use only its source rev (whatsapp: local rev, dirty
        # suffix, upstream pin) plus literals, never a per-run value.
        allowed = {
            "whatsapp": {"whatsapp_bridge_commit_sha[:7]", "whatsapp_local_rev",
                         "whatsapp_dirty_suffix | default('')"},
        }
        tag_files = list((ANSIBLE_DIR / "inventory").rglob("*.yml"))
        for service in SERVICES:
            with self.subTest(tag=service):
                defs = [
                    m.group(1)
                    for f in tag_files
                    for m in re.finditer(rf'(?m)^{service}_image_tag:\s*"([^"]*)"', f.read_text())
                ]
                self.assertTrue(defs, f"{service}_image_tag not defined")
                for template in defs:
                    exprs = {e.strip() for e in re.findall(r"\{\{(.*?)\}\}", template)}
                    self.assertLessEqual(
                        exprs, allowed.get(service, {f"{service}_source_rev"}), template
                    )

        # AND no prune handler fires: load handlers are notified only by the
        # checksummed archive copies; prune handlers only by load handlers.
        for service in SERVICES:
            with self.subTest(service=service):
                load_event = f"load {service} image"
                self.assertEqual(notifiers_of(load_event), [TASKS])
                notifying = [b for b in tasks if f'notify: "{load_event}"' in b]
                self.assertEqual(len(notifying), 1)
                self.assertEqual(modules_in(notifying[0]), ["copy"])

                prune_event = f"prune {service} tarballs"
                self.assertEqual(notifiers_of(prune_event), [HANDLERS])
                prune_notifiers = [b for b in handlers if f'- "{prune_event}"' in b]
                self.assertEqual([block_name(b) for b in prune_notifiers], [load_event])
                self.assertNotRegex(prune_notifiers[0], r"(?m)^\s+listen:")

        # AND the cache stays byte-identical: deletion happens only inside
        # prune handlers, and no task writes into the cache except the
        # checksummed copies and the directory ensure.
        for block in tasks:
            with self.subTest(task=block_name(block)):
                self.assertNotIn("state: absent", block)
                if CACHE_DIR in block and "dest:" in block:
                    self.assertEqual(modules_in(block), ["copy"])
        for block in handlers:
            if "state: absent" in block:
                with self.subTest(handler=block_name(block)):
                    self.assertRegex(block, r'listen: "prune \w+ tarballs"')


if __name__ == "__main__":
    unittest.main()
