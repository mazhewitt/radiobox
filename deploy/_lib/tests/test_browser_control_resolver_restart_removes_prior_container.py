"""Run from repo root: python3 -m unittest deploy._lib.tests.test_browser_control_resolver_restart_removes_prior_container

browser-control: `systemctl restart radiobox-resolver.service` with a prior
`radiobox-resolver` container still present. The Quadlet unit removes that
container in ExecStartPre before the new one starts, the new container joins
the gluetun (`bbc`) netns and listens on :3000, and no hook terminates a host
process holding the port: the resolver only ever runs as this container.
Dependency-free textual checks of the Quadlet template, per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import REPO_ROOT

RESOLVER = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates/radiobox-resolver.container.j2"
RESOLVER_ENV = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/resolver.env.j2"
HOOKS = ("ExecStartPre", "ExecStartPost", "ExecStart", "ExecStop", "ExecStopPost", "ExecReload")
HOST_PORT_KILLERS = re.compile(r"\b(fuser|lsof|ss|netstat|kill|pkill|killall)\b|node\s+index\.js|:3000")


def section(text: str, name: str) -> str:
    match = re.search(r"(?ms)^\[%s\]\s*$(.*?)(?=^\[|\Z)" % re.escape(name), text)
    return match.group(1) if match else ""


def directives(text: str, names) -> list:
    return [
        (m.group(1), m.group(2).strip())
        for m in re.finditer(r"(?m)^\s*(%s)\s*=\s*(.*)$" % "|".join(names), text)
    ]


class ResolverRestartRemovesPriorContainerTest(unittest.TestCase):
    # spec: browser-control/restart-with-pre-existing-orphan-fastify-process
    def test_restart_removes_prior_container_then_binds_3000_in_bbc_without_host_port_kill(self) -> None:
        unit = RESOLVER.read_text()
        container = section(unit, "Container")
        service = section(unit, "Service")

        # ExecStartPre force-removes the prior container (ignoring "no such
        # container"), so the new one starts on a clean name.
        self.assertEqual(
            directives(container, ("ContainerName",)),
            [("ContainerName", "radiobox-resolver")],
        )
        self.assertEqual(
            directives(service, ("ExecStartPre",)),
            [("ExecStartPre", "-/usr/bin/podman rm -f radiobox-resolver")],
        )

        # The new container lives in the gluetun netns and serves :3000 there.
        # Parsed directives, not substrings: the comments quote both lines.
        self.assertEqual(
            directives(container, ("Network",)),
            [("Network", "container:radiobox-gluetun")],
        )
        health = dict(directives(container, ("HealthCmd",)))
        self.assertIn("http://127.0.0.1:3000/health", health.get("HealthCmd", ""))
        self.assertIn("PORT={{ resolver_port | default('3000') }}", RESOLVER_ENV.read_text())

        # No hook hunts for a host-side orphan listener: there is no host
        # `node index.js` to clean up.
        for name, value in directives(unit, HOOKS):
            if name == "ExecStartPre" and value == "-/usr/bin/podman rm -f radiobox-resolver":
                continue
            self.fail(f"{RESOLVER.name}: unexpected hook {name}={value}")
        for name, value in directives(unit, ("ExecStartPre",)):
            self.assertIsNone(HOST_PORT_KILLERS.search(value), f"{name}={value}")


if __name__ == "__main__":
    unittest.main()
