"""Run from repo root: python3 -m unittest deploy._lib.tests.test_browser_control_units

Static checks of the browser-control deployment surface: the Chromium and
resolver Quadlet units restart cleanly without touching their neighbours, and
the Chromium image is built from this repo, shipped by save/copy/load and
pinned by an exact tag. Dependency-free (no pyyaml/jinja2), per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import (
    REPO_ROOT,
    directive,
    parse_sections,
)

TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
CHROMIUM_UNIT = TEMPLATES / "radiobox-bbc-chromium.container.j2"
RESOLVER_UNIT = TEMPLATES / "radiobox-resolver.container.j2"
GLUETUN_UNIT = TEMPLATES / "radiobox-gluetun.container.j2"
CHROMIUM_DIR = REPO_ROOT / "resolver/chromium"
IMAGE_TASKS = REPO_ROOT / "deploy/ansible/roles/image_delivery/tasks/main.yml"
IMAGE_HANDLERS = REPO_ROOT / "deploy/ansible/roles/image_delivery/handlers/main.yml"
GROUP_VARS = REPO_ROOT / "deploy/ansible/inventory/group_vars/all.yml"

CHROMIUM_IMAGE = "localhost/radiobox-bbc-chromium:{{ chromium_image_tag }}"


def all_values(lines: list[str], key: str) -> list[str]:
    return [l.split("=", 1)[1].strip() for l in lines if l.startswith(f"{key}=")]


def unit_names(lines: list[str]) -> set[str]:
    """Every unit named by an ordering/requirement directive in [Unit]."""
    names: set[str] = set()
    for key in ("After", "Wants", "Requires", "BindsTo", "PartOf"):
        for value in all_values(lines, key):
            names.update(value.split())
    return names


class ChromiumRestartTest(unittest.TestCase):
    # spec: browser-control/chromium-container-restart-after-a-clean-stop
    def test_chromium_restart_removes_prior_container_relays_cdp_and_leaves_gluetun(self) -> None:
        sections = parse_sections(CHROMIUM_UNIT.read_text())
        service = sections.get("Service", [])
        container = sections.get("Container", [])

        # THEN a prior container with the same name is removed first.
        self.assertEqual(
            directive(container, "ContainerName"), "radiobox-bbc-chromium")
        self.assertIn(
            "-/usr/bin/podman rm -f radiobox-bbc-chromium",
            all_values(service, "ExecStartPre"))

        # AND CDP is exposed on 9222 inside the bbc (gluetun) netns.
        self.assertEqual(
            directive(container, "Network"), "container:radiobox-gluetun")
        entrypoint = (CHROMIUM_DIR / "entrypoint.sh").read_text()
        self.assertRegex(
            entrypoint,
            r"socat TCP-LISTEN:9222,bind=0\.0\.0\.0[^\n]*TCP:127\.0\.0\.1:9223")
        self.assertIn("--remote-debugging-port=9223", entrypoint)

        # AND Gluetun is unaffected: chromium's unit never stops/restarts
        # gluetun (PartOf/BindsTo point only from chromium to gluetun, so a
        # chromium restart does not propagate), and gluetun is not PartOf
        # chromium.
        for cmd in all_values(service, "ExecStartPre") + all_values(service, "ExecStopPost"):
            self.assertNotIn("radiobox-gluetun", cmd)
        gluetun_unit = parse_sections(GLUETUN_UNIT.read_text()).get("Unit", [])
        for key in ("PartOf", "BindsTo", "Requires"):
            for value in all_values(gluetun_unit, key):
                self.assertNotIn("radiobox-bbc-chromium", value)


class ResolverRestartTest(unittest.TestCase):
    # spec: browser-control/fastify-restart-after-a-clean-stop
    def test_resolver_restart_replaces_container_binds_3000_and_leaves_chromium(self) -> None:
        sections = parse_sections(RESOLVER_UNIT.read_text())
        service = sections.get("Service", [])
        container = sections.get("Container", [])

        # THEN all children of the prior instance end before the new one
        # starts: Fastify runs as the Quadlet container, and the prior
        # container (with every process in it) is force-removed first.
        self.assertEqual(directive(container, "ContainerName"), "radiobox-resolver")
        self.assertIn(
            "-/usr/bin/podman rm -f radiobox-resolver",
            all_values(service, "ExecStartPre"))

        # AND the new instance binds 3000 inside bbc.
        self.assertEqual(
            directive(container, "Network"), "container:radiobox-gluetun")
        self.assertTrue(
            directive(container, "HealthCmd").endswith("http://127.0.0.1:3000/health"))

        # AND the Chromium container is unaffected.
        self.assertFalse(
            any("chromium" in name for name in unit_names(sections.get("Unit", []))))
        for cmd in all_values(service, "ExecStartPre"):
            self.assertNotIn("chromium", cmd)
        chromium_unit = parse_sections(CHROMIUM_UNIT.read_text()).get("Unit", [])
        self.assertNotIn("radiobox-resolver.service", unit_names(chromium_unit))


class ChromiumImageDeliveryTest(unittest.TestCase):
    # spec: browser-control/image-is-built-and-loaded-on-the-guest
    def test_image_built_from_repo_containerfile_loaded_and_pinned(self) -> None:
        tasks = IMAGE_TASKS.read_text()

        # THEN a Containerfile in this repo is built with a deterministic tag.
        self.assertTrue((CHROMIUM_DIR / "Containerfile").is_file())
        build = re.search(
            r"podman build\s+-t \"(?P<tag>[^\"]+)\"\s+-f resolver/chromium/Containerfile",
            tasks)
        self.assertIsNotNone(build, "no podman build of resolver/chromium/Containerfile")
        self.assertEqual(build.group("tag"), CHROMIUM_IMAGE)
        tag_def = re.search(r"^chromium_image_tag:\s*\"(.+)\"$", GROUP_VARS.read_text(), re.M)
        self.assertIsNotNone(tag_def)
        self.assertIn("{{ chromium_source_rev }}", tag_def.group(1))
        self.assertNotIn("latest", tag_def.group(1))

        # AND it is loaded onto the guest by save -> copy -> load.
        archive = "radiobox-bbc-chromium-{{ chromium_image_tag }}.tar"
        self.assertRegex(
            tasks, r"podman save -o \"[^\"]*" + re.escape(archive) + r"\"\s+\""
            + re.escape(CHROMIUM_IMAGE) + "\"")
        self.assertIn(f"dest: \"/var/cache/radiobox/images/{archive}\"", tasks)
        self.assertIn('notify: "load chromium image"', tasks)
        self.assertIn(
            f"podman load -i /var/cache/radiobox/images/{archive}",
            IMAGE_HANDLERS.read_text())

        # AND the unit references that exact tag, never :latest.
        container = parse_sections(CHROMIUM_UNIT.read_text()).get("Container", [])
        self.assertEqual(directive(container, "Image"), CHROMIUM_IMAGE)
        self.assertEqual(directive(container, "Pull"), "never")


if __name__ == "__main__":
    unittest.main()
