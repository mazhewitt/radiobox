"""Run from repo root: python3 -m unittest deploy._lib.tests.test_quadlet_healthcheck_stanza

A hung /health handler must not freeze the Podman healthcheck: the in-command
curl carries --connect-timeout and --max-time (bounded below HealthInterval),
so each probe aborts with a failure and the timer keeps firing; on sustained
failure HealthOnFailure=kill lets systemd's Restart= recover the unit.

Two proofs: a textual one on the stanza knobs, and a behavioural one that
runs each template's own HealthCmd curl (port rewritten) against a local
socket that accepts the request and never replies -- a hung handler -- and
asserts curl aborts with a failure exit within its --max-time bound.
Dependency-free (no pyyaml/jinja2), per deploy/TESTING.md.
"""

from __future__ import annotations

import re
import shlex
import socket
import subprocess
import threading
import time
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import (
    REPO_ROOT,
    directive,
    parse_sections,
    to_seconds,
)

TEMPLATES = REPO_ROOT / "deploy/ansible/roles/quadlet_install/templates"
UNITS = {
    "radiobox-orchestrator": 8080,
    "radiobox-resolver": 3000,
    "radiobox-piper": 8091,
}


class HungHealthHandlerTest(unittest.TestCase):
    # spec: container-self-healing/a-hung-health-handler-does-not-freeze-the-probe
    def test_probe_is_time_bounded_within_interval_and_kills_on_failure(self) -> None:
        for unit, port in UNITS.items():
            with self.subTest(unit=unit):
                text = (TEMPLATES / f"{unit}.container.j2").read_text()
                container = parse_sections(text).get("Container", [])
                cmd = directive(container, "HealthCmd")
                self.assertIsNotNone(cmd, f"{unit}: no HealthCmd in [Container]")
                self.assertTrue(cmd.startswith("curl "), cmd)
                self.assertIn("-f", cmd.split()[1], "curl must fail on HTTP errors")
                max_time = re.search(r"--max-time (\d+)\b", cmd)
                connect = re.search(r"--connect-timeout (\d+)\b", cmd)
                self.assertIsNotNone(max_time, f"{unit}: curl lacks --max-time")
                self.assertIsNotNone(connect, f"{unit}: curl lacks --connect-timeout")
                self.assertTrue(cmd.endswith(f"http://127.0.0.1:{port}/health"), cmd)

                interval = directive(container, "HealthInterval")
                self.assertIsNotNone(interval, f"{unit}: no HealthInterval")
                self.assertLess(int(max_time.group(1)), to_seconds(interval),
                                "probe must abort before the next interval fires")
                self.assertLessEqual(int(connect.group(1)), int(max_time.group(1)))
                self.assertEqual(directive(container, "HealthRetries"), "2")
                self.assertEqual(directive(container, "HealthOnFailure"), "kill")

    # spec: container-self-healing/a-hung-health-handler-does-not-freeze-the-probe
    def test_template_curl_aborts_with_failure_against_a_hung_handler(self) -> None:
        server = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        server.bind(("127.0.0.1", 0))
        server.listen(8)
        hung_port = server.getsockname()[1]
        held: list[socket.socket] = []
        stop = threading.Event()

        def accept_and_hang() -> None:
            # Accept, read the request, never answer: a /health handler blocked
            # on a wedged subsystem, as seen from the probe.
            server.settimeout(0.2)
            while not stop.is_set():
                try:
                    conn, _ = server.accept()
                except OSError:
                    continue
                held.append(conn)

        acceptor = threading.Thread(target=accept_and_hang, daemon=True)
        acceptor.start()
        self.addCleanup(server.close)
        self.addCleanup(lambda: [c.close() for c in held])
        self.addCleanup(stop.set)

        probes = {}
        for unit, port in UNITS.items():
            container = parse_sections((TEMPLATES / f"{unit}.container.j2").read_text())["Container"]
            cmd = directive(container, "HealthCmd")
            interval = to_seconds(directive(container, "HealthInterval"))
            argv = [a.replace(f"127.0.0.1:{port}", f"127.0.0.1:{hung_port}") for a in shlex.split(cmd)]
            self.assertIn(f"http://127.0.0.1:{hung_port}/health", argv, f"{unit}: port not rewritten")
            started = time.monotonic()
            probes[unit] = (subprocess.Popen(argv, stdout=subprocess.DEVNULL,
                                             stderr=subprocess.DEVNULL), started, interval)

        for unit, (proc, started, interval) in probes.items():
            with self.subTest(unit=unit):
                # Deadline = the health timer's own interval: a probe still
                # running when the next one is due has frozen the timer.
                try:
                    rc = proc.wait(timeout=interval - (time.monotonic() - started))
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    self.fail(f"{unit}: probe still blocked after HealthInterval={interval}s")
                self.assertGreater(time.monotonic() - started, 1.0,
                                   f"{unit}: curl exited before reaching the hung handler")
                self.assertNotEqual(rc, 0, f"{unit}: probe reported success on a hung handler")
                self.assertEqual(rc, 28, f"{unit}: expected curl operation-timeout (28), got {rc}")


if __name__ == "__main__":
    unittest.main()
