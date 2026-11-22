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
import subprocess
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
PRUNE_SCRIPT = REPO_ROOT / "deploy/ansible/roles/image_delivery/files/radiobox-prune-images.sh"
IMAGE_DELIVERY_HANDLERS = (
    REPO_ROOT / "deploy/ansible/roles/image_delivery/handlers/main.yml"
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

    def test_prune_runs_after_the_restart_handlers(self):
        # Handler-file declaration order is the firing order at flush. The
        # image prune must come after the restarts so the freshly-loaded image
        # is already claimed by a running container and cannot be reaped.
        handlers = IMAGE_DELIVERY_HANDLERS.read_text()
        self.assertIn('listen: "prune podman images"', handlers)
        # Compare handler *declarations*, not the notify references above them.
        declaration = "- name: podman images — prune superseded radiobox builds"
        self.assertIn(declaration, handlers)
        self.assertLess(
            handlers.index("- name: restart airplay"),
            handlers.index(declaration),
            "image prune must be declared after the restart handlers",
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


if __name__ == "__main__":
    unittest.main()
