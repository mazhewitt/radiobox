"""Run from repo root: python3 -m unittest deploy._lib.tests.test_browser_control_resolver_restart_spares_chromium

browser-control: `systemctl restart radiobox-resolver.service` leaves the
Chromium container running. systemd only propagates a restart of a unit to
units that declare PartOf=/BindsTo=/Requires=/Requisite= on it (or that it
lists in PropagatesReloadTo/Upholds), and the resolver's own ExecStartPre
removes only its own container. Dependency-free textual checks of the
Quadlet templates, per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import REPO_ROOT

TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
RESOLVER = TEMPLATES / "radiobox-resolver.container.j2"
CHROMIUM = TEMPLATES / "radiobox-bbc-chromium.container.j2"
RESTART_COUPLINGS = ("PartOf", "BindsTo", "Requires", "Requisite", "Upholds", "PropagatesStopTo")


def directives(text: str, names) -> list:
    return [
        (m.group(1), m.group(2))
        for m in re.finditer(r"(?m)^\s*(%s)\s*=\s*(.*)$" % "|".join(names), text)
    ]


class ResolverRestartSparesChromiumTest(unittest.TestCase):
    # spec: browser-control/resolver-restart-leaves-chromium-running
    def test_restarting_the_resolver_unit_does_not_stop_or_remove_chromium(self) -> None:
        chromium = CHROMIUM.read_text()
        resolver = RESOLVER.read_text()

        # Chromium is not coupled to the resolver unit: a resolver restart
        # does not propagate to it.
        for name, value in directives(chromium, RESTART_COUPLINGS):
            self.assertNotIn("radiobox-resolver", value, f"{CHROMIUM.name}: {name}={value}")

        # The resolver does not pull Chromium down with it.
        for name, value in directives(resolver, RESTART_COUPLINGS + ("PropagatesReloadTo",)):
            self.assertNotIn("chromium", value, f"{RESOLVER.name}: {name}={value}")

        # The resolver's start/stop hooks touch only its own container.
        hooks = directives(resolver, ("ExecStartPre", "ExecStartPost", "ExecStop", "ExecStopPost"))
        self.assertTrue(hooks)
        for name, value in hooks:
            self.assertNotIn("chromium", value, f"{RESOLVER.name}: {name}={value}")
        self.assertIn("ExecStartPre=-/usr/bin/podman rm -f radiobox-resolver", resolver)


if __name__ == "__main__":
    unittest.main()
