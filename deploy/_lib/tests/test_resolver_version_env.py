"""Run from repo root: python3 -m unittest deploy._lib.tests.test_resolver_version_env

.scratch/spec-trace-followups/20 unit 6: the resolver's /health reports the
deployed build identifier. resolver/src/health.ts reads
RADIOBOX_RESOLVER_VERSION; the Quadlet passes the image tag (which carries the
build rev, debian-trixie-<rev>) through. The line lives in the Quadlet, not in
resolver.env.j2: env_rendering runs before image_delivery sets
resolver_source_rev, so the env template must never reference the tag.

Dependency-free text assertion (the gate's bare python3 has no jinja2, so a
render test would always skip there). Wiring proof only: the end-to-end
/health readback after a deploy is not exercised, so the scenario
resolver-packaging/upgrade-path-is-image-build-image-load-restart stays in the
traceability baseline.
"""

from __future__ import annotations

import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
QUADLET = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2"
LINE = "Environment=RADIOBOX_RESOLVER_VERSION={{ resolver_image_tag }}\n"


class ResolverVersionWiringTests(unittest.TestCase):
    def test_quadlet_passes_image_tag_as_resolver_version(self):
        text = QUADLET.read_text()
        self.assertEqual(text.count(LINE), 1)
        self.assertEqual(text.count("RADIOBOX_RESOLVER_VERSION="), 1)
        # In the [Container] section, where Environment= is honoured.
        container = text.split("[Container]", 1)[1].split("[Service]", 1)[0]
        self.assertIn(LINE, container)


if __name__ == "__main__":
    unittest.main()
