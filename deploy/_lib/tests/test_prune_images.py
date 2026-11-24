"""Run from repo root: python3 -m unittest deploy._lib.tests.test_prune_images

Coverage for the loaded-image pruner (`radiobox-prune-images.sh --select`).

Why this exists: the `prune <service> tarballs` handlers bound
/var/cache/radiobox/images/, but nothing bounded the podman image store those
tarballs are loaded into. Every deploy added ~1.9GB to
/var/lib/containers/storage and nothing removed it. Measured on the Pi
2026-07-31: 332 images / 34.8GB, 29.9GB unused, root filesystem 94% full —
which in turn made journald vacuum every archived journal (SystemKeepFree wins
over MaxRetentionSec), collapsing on-box log retention to a few hours.

The selection logic must: keep the newest N per radiobox repository, always
reap untagged leftovers, and never propose a third-party image (gluetun,
librespot) for removal. Protection of *in-use* images is delegated to
`podman rmi`, which refuses them — that is deliberate and not modelled here.
"""

from __future__ import annotations

import json
import re
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
PRUNE_SCRIPT = REPO_ROOT / "deploy/ansible/roles/image_delivery/files/radiobox-prune-images.sh"
IMAGE_DELIVERY_HANDLERS = (
    REPO_ROOT / "deploy/ansible/roles/image_delivery/handlers/main.yml"
)
# The image prune lives in a role loaded after quadlet_install so it fires
# after the restarts that actually run.
IMAGE_PRUNE_HANDLERS = (
    REPO_ROOT / "deploy/ansible/roles/service_lifecycle/handlers/main.yml"
)


def img(image_id: str, names: list[str] | None, created: int) -> dict:
    entry: dict = {"Id": image_id, "Created": created}
    if names is not None:
        entry["Names"] = names
    return entry


def select(images: list[dict], keep: int = 2) -> list[str]:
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


class PruneSelectionTests(unittest.TestCase):
    def test_keeps_the_newest_n_per_repository(self):
        images = [
            img("new", ["localhost/radiobox-orchestrator:c"], 300),
            img("mid", ["localhost/radiobox-orchestrator:b"], 200),
            img("old", ["localhost/radiobox-orchestrator:a"], 100),
        ]
        self.assertEqual(select(images, keep=2), ["old"])

    def test_each_repository_is_bounded_independently(self):
        images = [
            img("orch-new", ["localhost/radiobox-orchestrator:b"], 200),
            img("orch-old", ["localhost/radiobox-orchestrator:a"], 100),
            img("wake-new", ["localhost/radiobox-wakeword:b"], 200),
            img("wake-old", ["localhost/radiobox-wakeword:a"], 100),
        ]
        # keep=1 leaves exactly one image per repo, not one overall.
        self.assertEqual(sorted(select(images, keep=1)), ["orch-old", "wake-old"])

    def test_never_proposes_third_party_images(self):
        # gluetun / librespot are upstream images we pull, not build. Reaping
        # them would force a re-pull on every deploy and break an offline Pi.
        images = [
            img("gluetun", ["docker.io/qmcgaw/gluetun:latest"], 100),
            img("librespot", ["docker.io/giof71/librespot:bookworm-2026-03-14"], 90),
            img("orch", ["localhost/radiobox-orchestrator:a"], 80),
        ]
        self.assertEqual(select(images, keep=1), [])

    def test_reaps_untagged_leftovers_regardless_of_keep(self):
        # `podman load` moving a tag onto a new layer leaves the old one
        # untagged; 332-image sprawl on the Pi included several of these.
        images = [
            img("dangling", [], 100),
            img("dangling2", None, 90),
            img("orch", ["localhost/radiobox-orchestrator:a"], 80),
        ]
        self.assertEqual(sorted(select(images, keep=5)), ["dangling", "dangling2"])

    # spec: pi-deployment/a-multi-tagged-image-counts-once-against-the-retention-budget
    def test_a_multi_tagged_image_consumes_one_keep_slot_not_one_per_tag(self):
        # `podman images --format json` emits ONE ENTRY PER TAG, repeating the
        # same Id. Observed on the Pi 2026-07-31: 33 entries for 26 distinct
        # images, one of them listed three times. Counting entries instead of
        # images would let a single 3-tag build fill a keep=2 budget on its own
        # and evict genuinely distinct newer builds — silently destroying the
        # rollback targets this retention exists to preserve.
        tags = [
            "localhost/radiobox-orchestrator:a",
            "localhost/radiobox-orchestrator:b",
            "localhost/radiobox-orchestrator:c",
        ]
        images = [
            img("multi", tags, 300),
            img("multi", tags, 300),
            img("multi", tags, 300),
            img("second", ["localhost/radiobox-orchestrator:d"], 200),
            img("oldest", ["localhost/radiobox-orchestrator:e"], 100),
        ]
        self.assertEqual(select(images, keep=2), ["oldest"])

    def test_a_repeated_id_is_only_emitted_once(self):
        tags = ["localhost/radiobox-resolver:a", "localhost/radiobox-resolver:b"]
        images = [
            img("newest", ["localhost/radiobox-resolver:new"], 300),
            img("dupe", tags, 100),
            img("dupe", tags, 100),
        ]
        self.assertEqual(select(images, keep=1), ["dupe"])

    def test_nothing_to_remove_when_under_the_limit(self):
        images = [img("orch", ["localhost/radiobox-orchestrator:a"], 100)]
        self.assertEqual(select(images, keep=2), [])

    def test_empty_and_malformed_input_are_safe(self):
        self.assertEqual(select([], keep=2), [])
        for payload in ("", "null", "not json"):
            result = subprocess.run(
                ["bash", str(PRUNE_SCRIPT), "--select"],
                input=payload,
                capture_output=True,
                text=True,
                env={"PATH": "/usr/bin:/bin:/usr/local/bin"},
                timeout=30,
            )
            self.assertEqual(
                result.returncode, 0, f"selector must not fail on {payload!r}"
            )
            self.assertEqual(result.stdout.strip(), "")


class PruneWiringTests(unittest.TestCase):
    def test_script_exists_and_is_executable(self):
        self.assertTrue(PRUNE_SCRIPT.exists(), f"missing pruner: {PRUNE_SCRIPT}")
        self.assertTrue(PRUNE_SCRIPT.stat().st_mode & 0o111, "pruner must be executable")

    def test_the_pruner_is_installed_by_a_task_not_a_handler(self):
        # A handler-installed script only lands on a deploy where some image
        # actually loaded, so a deploy changing only the pruner would leave the
        # old copy on the target — the same staleness that left the driftwatch
        # script three days out of date on the Pi. Guard against re-introducing
        # it here rather than rediscovering it in production.
        handlers = IMAGE_DELIVERY_HANDLERS.read_text()
        tasks = (
            REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
        ).read_text()
        self.assertIn("radiobox-prune-images.sh", tasks)
        self.assertNotIn(
            "src: radiobox-prune-images.sh",
            handlers,
            "the pruner install must not be gated on an image having loaded",
        )

    def test_refused_removals_are_reported_separately_from_none_attempted(self):
        # `podman rmi` refusing an in-use image is expected, but "nothing to
        # remove" and "every removal was rejected" must not print the same
        # line — the second is a symptom worth seeing in the deploy log.
        script = PRUNE_SCRIPT.read_text()
        self.assertIn("refused", script)

    # spec: pi-deployment/superseded-builds-are-reclaimed
    def test_prune_runs_after_the_restart_handlers(self):
        # The image prune must fire after every restart that actually runs, so
        # the freshly loaded image is already claimed by a running container
        # and cannot be reaped. A notify resolves to the LAST-loaded handler of
        # that name (quadlet_install's copy), so compare against that one —
        # image_delivery's own `restart <svc>` handlers never run.
        prune = "podman images — prune superseded radiobox builds"
        services = LoadFailureIsolationTests.services_in(
            _handler_blocks(IMAGE_DELIVERY_HANDLERS.read_text())
        )
        for playbook in PLAYBOOKS_WITH_IMAGE_DELIVERY:
            handlers = _play_handlers(playbook)
            names = [n for _, n, _ in handlers]
            self.assertEqual(names.count(prune), 1, playbook.name)
            prune_at = names.index(prune)
            self.assertIn('listen: "prune podman images"', handlers[prune_at][2])
            self.assertIn(
                "podman images — log prune result", names[prune_at + 1:],
                f"{playbook.name}: prune result must be logged after the prune",
            )
            for svc in services:
                restart = f"restart {svc}"
                effective = len(names) - 1 - names[::-1].index(restart)
                self.assertLess(
                    effective, prune_at,
                    f"{playbook.name}: effective {restart!r} "
                    f"({handlers[effective][0]}) fires after the image prune",
                )

    def test_every_load_handler_notifies_the_image_prune(self):
        handlers = IMAGE_DELIVERY_HANDLERS.read_text()
        loads = [
            b for b in handlers.split("- name: load ")[1:]
        ]
        self.assertTrue(loads, "expected load handlers")
        for block in loads:
            service = block.split(" image", 1)[0]
            notify_section = block.split("notify:", 1)[1].split("- name:", 1)[0]
            self.assertIn(
                "prune podman images",
                notify_section,
                f"load handler for {service!r} must notify the image prune",
            )


def _handler_blocks(text: str) -> dict[str, str]:
    """Map each handler's `- name:` to its body (text up to the next handler)."""
    blocks = {}
    for chunk in ("\n" + text).split("\n- name: ")[1:]:
        name, _, body = chunk.partition("\n")
        blocks[name.strip()] = body
    return blocks


PLAYBOOKS_WITH_IMAGE_DELIVERY = [
    REPO_ROOT / "deploy/ansible/update.yml",
    REPO_ROOT / "deploy/ansible/bootstrap.yml",
]


def _play_handlers(playbook: Path) -> list[tuple[str, str, str]]:
    """(role, handler name, body) for every role handler, in play order."""
    roles = [
        line.split("role:", 1)[1].strip()
        for line in playbook.read_text().splitlines()
        if line.strip().startswith("- role:")
    ]
    assert "image_delivery" in roles, playbook
    out = []
    for role in roles:
        f = REPO_ROOT / "deploy/ansible/roles" / role / "handlers/main.yml"
        if f.exists():
            out += [(role, n, b) for n, b in _handler_blocks(f.read_text()).items()]
    return out


class LoadFailureIsolationTests(unittest.TestCase):
    # Text assertions only: no offline harness runs real Ansible handler
    # semantics, so these prove the file's structure, not the runtime outcome.

    def setUp(self):
        self.text = IMAGE_DELIVERY_HANDLERS.read_text()
        self.blocks = _handler_blocks(self.text)
        self.services = self.services_in(self.blocks)
        self.assertEqual(len(self.services), 8)

    @staticmethod
    def services_in(blocks: dict[str, str]) -> list[str]:
        return [
            n[len("load "):-len(" image")]
            for n in blocks
            if n.startswith("load ") and n.endswith(" image")
        ]

    # spec: pi-deployment/load-failure-preserves-rollback-tarballs
    def test_a_failed_load_cannot_end_other_services_handlers(self):
        # Default Ansible ends handler execution for the host when a handler
        # fails; one bad tarball would then suppress every other service's
        # prune. Each load handler must therefore never fail the handler run.
        for svc in self.services:
            body = self.blocks[f"load {svc} image"]
            self.assertIn("failed_when: false", body, f"load {svc} image")
            self.assertIn(
                f"{svc}_load.rc != 0", body.split("changed_when:", 1)[1].split("\n", 1)[0],
                f"a failed {svc} load must still notify so the failure check runs",
            )

    def test_each_service_prune_is_gated_on_its_own_load(self):
        gate = "when: {svc}_load.rc | default(0) == 0"
        for svc in self.services:
            prune_steps = [
                body for name, body in self.blocks.items()
                if f'listen: "prune {svc} tarballs"' in body
            ]
            self.assertEqual(len(prune_steps), 4, svc)
            for body in prune_steps:
                self.assertIn(gate.format(svc=svc), body, svc)
                for other in self.services:
                    if other != svc:
                        self.assertNotIn(f"{other}_load", body, svc)

    def test_a_failed_load_fails_the_host_before_any_restart_fires(self):
        # Handlers fire in the play's handler-list order (roles in play
        # order), and a notify resolves to the LAST-loaded handler of that
        # name — so `restart <svc>` runs quadlet_install's ungated copy, not
        # image_delivery's. The failure stop must come after every tarball
        # prune yet before every restart that actually fires, so a service is
        # never restarted onto a tag whose load failed.
        name = "image loads — fail if any podman load failed"
        body = self.blocks[name]
        self.assertIn("ansible.builtin.fail", body)
        self.assertIn('listen: "prune podman images"', body)
        for svc in self.services:
            self.assertIn(f"{svc}_load", body, svc)
        for playbook in PLAYBOOKS_WITH_IMAGE_DELIVERY:
            handlers = _play_handlers(playbook)
            names = [n for _, n, _ in handlers]
            fail_at = names.index(name)
            for i, (role, _, hbody) in enumerate(handlers):
                if role == "image_delivery" and "tarballs\"" in hbody:
                    self.assertLess(i, fail_at, f"{playbook.name}: prune after fail")
            for svc in self.services:
                restart = f"restart {svc}"
                effective = len(names) - 1 - names[::-1].index(restart)
                self.assertGreater(
                    effective, fail_at,
                    f"{playbook.name}: effective {restart!r} "
                    f"({handlers[effective][0]}) fires before the load-failure stop",
                )


def _run_pruner(images: list[dict], in_use: set[str], keep: int) -> tuple[str, list[list[str]]]:
    """Run the full pruner (not --select) against a fake `podman` on PATH.

    The fake models the podman contract the pruner relies on: `rmi` without a
    force flag refuses an image that backs a container. Returns the pruner's
    stdout and the argv of every `rmi` call.
    """
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        (d / "images.json").write_text(json.dumps(images))
        (d / "in_use").write_text("".join(f"{i}\n" for i in sorted(in_use)))
        fake = d / "podman"
        fake.write_text(
            "#!/bin/bash\n"
            f'D="{d}"\n'
            'case "$1" in\n'
            '  images) cat "$D/images.json" ;;\n'
            '  rmi)\n'
            '    echo "$*" >> "$D/rmi.log"\n'
            '    for a in "$@"; do case "$a" in -f|--force) exit 0 ;; esac; done\n'
            '    grep -qx "$2" "$D/in_use" && exit 2\n'
            '    exit 0 ;;\n'
            '  *) exit 0 ;;\n'
            'esac\n'
        )
        fake.chmod(0o755)
        result = subprocess.run(
            ["bash", str(PRUNE_SCRIPT)],
            capture_output=True,
            text=True,
            env={
                "PATH": f"{d}:/usr/bin:/bin:/usr/local/bin",
                "RADIOBOX_IMAGE_KEEP": str(keep),
            },
            timeout=30,
        )
        assert result.returncode == 0, f"pruner failed: {result.stderr!r}"
        log = d / "rmi.log"
        calls = [l.split() for l in log.read_text().splitlines()] if log.exists() else []
        return result.stdout, calls


def _task_block(text: str, name: str) -> str:
    """Body of the top-level task `- name: <name>` up to the next top-level item."""
    start = text.index(f"\n- name: {name}\n")
    rest = text[start + 1:]
    m = re.search(r"\n(?=\S)", rest)
    return rest[: m.start()] if m else rest


class PruneRunTests(unittest.TestCase):
    # spec: pi-deployment/a-running-service-s-image-is-never-reclaimed
    def test_a_running_image_and_third_party_images_survive_the_prune(self):
        images = [
            img("o3", ["localhost/radiobox-orchestrator:c"], 300),
            img("o2", ["localhost/radiobox-orchestrator:b"], 200),
            img("running-old", ["localhost/radiobox-orchestrator:a"], 10),
            img("gluetun", ["docker.io/qmcgaw/gluetun:latest"], 3),
            # Older third-party pulls, more of them than the keep budget.
            img("gluetun-old", ["docker.io/qmcgaw/gluetun:v3.39"], 2),
            img("gluetun-older", ["docker.io/qmcgaw/gluetun:v3.38"], 1),
            img("librespot", ["docker.io/giof71/librespot:bookworm"], 3),
            img("librespot-old", ["docker.io/giof71/librespot:bookworm-1"], 2),
            img("librespot-older", ["docker.io/giof71/librespot:bookworm-0"], 1),
        ]
        out, calls = _run_pruner(images, in_use={"running-old", "gluetun"}, keep=2)
        # The old running image is proposed, but never with a force flag, so
        # podman's in-use refusal stands and the run carries on.
        self.assertEqual(calls, [["rmi", "running-old"]])
        for call in calls:
            self.assertNotIn("-f", call)
            self.assertNotIn("--force", call)
        self.assertIn("removed 0 superseded image(s), 1 refused (in use)", out)
        attempted = {c[1] for c in calls}
        for third_party in ("gluetun", "librespot"):
            self.assertFalse(
                {i for i in attempted if i.startswith(third_party)},
                f"no {third_party} image may be removed",
            )


class PrunerRefreshTests(unittest.TestCase):
    # spec: pi-deployment/the-pruner-itself-is-refreshed-by-a-deploy-that-changes-it
    def test_a_script_only_deploy_installs_the_pruner_the_handler_runs(self):
        tasks = (
            REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
        ).read_text()
        task = _task_block(tasks, "Install the loaded-image pruner")
        # An ordinary copy task: runs on every deploy, re-copies on any content
        # change, and nothing ties it to an image having loaded.
        self.assertIn("ansible.builtin.copy:", task)
        self.assertIn("src: radiobox-prune-images.sh", task)
        self.assertIn("dest: /usr/local/bin/radiobox-prune-images.sh", task)
        for guard in ("when:", "tags:", "listen:", "notify:"):
            self.assertNotIn(guard, task)
        # The next prune executes the installed copy.
        run = _handler_blocks(IMAGE_PRUNE_HANDLERS.read_text())[
            "podman images — prune superseded radiobox builds"
        ]
        self.assertIn("cmd: /usr/local/bin/radiobox-prune-images.sh", run)


if __name__ == "__main__":
    unittest.main()
