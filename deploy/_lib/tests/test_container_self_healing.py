"""Run from repo root: python3 -m unittest deploy._lib.tests.test_container_self_healing

Restart-storm guard (container-self-healing): every guarded first-party
Quadlet declares StartLimitIntervalSec=300s and StartLimitBurst=10 in [Unit],
and the verification role asserts the *effective* systemctl values per unit,
failing the deploy (naming the unit via the loop item) when the interval reads
the 10s fallback that a [Service]-placed knob produces.

Dependency-free (no pyyaml/jinja2), per deploy/TESTING.md; no playbook is run.
"""

from __future__ import annotations

import ast
import re
import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import directive, parse_sections
from deploy._lib.tests.test_verify_manifest import (
    PI_LAYERS,
    VERIFICATION_ROLE,
    VM_LAYERS,
    evaluate_guarded_units,
)
from deploy._lib.tests.test_quadlet_healthcheck_stanza import TEMPLATES

INTERVAL_TASK = "Restart-storm guard: StartLimitIntervalSec honoured"
BURST_TASK = "Restart-storm guard: StartLimitBurst honoured"
# systemd's DefaultStartLimitIntervalSec, as `systemctl show` renders it.
FALLBACK_VALUES = ("10000000", "10s")


def guarded_units() -> list[str]:
    units: list[str] = []
    for layers in (PI_LAYERS, VM_LAYERS):
        for unit in evaluate_guarded_units(layers):
            if unit not in units:
                units.append(unit)
    return units


def role_task(name_prefix: str) -> str:
    role = VERIFICATION_ROLE.read_text()
    start = role.index(f'- name: "{name_prefix}')
    end = role.find("\n- name:", start + 1)
    return role[start:end if end != -1 else len(role)]


def interval_accepted_values() -> list[str]:
    task = role_task(INTERVAL_TASK)
    m = re.search(r"failed_when: startlimit_check\.stdout \| trim not in (\[[^\]]*\])", task)
    if not m:
        raise AssertionError(f"interval failed_when not in the expected shape:\n{task}")
    return ast.literal_eval(m.group(1))


def interval_task_fails(stdout: str) -> bool:
    """Evaluate the role's failed_when for one loop item's `systemctl show` output."""
    return stdout.strip() not in interval_accepted_values()


def effective_interval(template_text: str) -> str:
    """What `systemctl show -p StartLimitIntervalUSec` reports for a unit:
    systemd reads the knob only from [Unit]; anywhere else it falls back to 10s."""
    unit = parse_sections(template_text).get("Unit", [])
    value = directive(unit, "StartLimitIntervalSec")
    if value is None:
        return FALLBACK_VALUES[0]
    seconds = {"300s": 300, "5min": 300}.get(value)
    if seconds is None:
        raise AssertionError(f"unexpected StartLimitIntervalSec={value!r}")
    return str(seconds * 1_000_000)


def misplace_guard(template_text: str) -> str:
    """Move StartLimitIntervalSec from [Unit] to [Service] (the regression)."""
    line = re.search(r"(?m)^StartLimitIntervalSec=.*\n", template_text).group(0)
    moved = template_text.replace(line, "", 1)
    return re.sub(r"(?m)^\[Service\]\n", lambda m: m.group(0) + line, moved, count=1)


class EffectiveIntervalTests(unittest.TestCase):
    # spec: container-self-healing/effective-interval-matches-the-intended-value
    def test_every_guarded_template_declares_300s_and_burst_10_in_unit_and_deploy_asserts_them(self):
        units = guarded_units()
        self.assertIn("radiobox-piper", units)
        for unit in units:
            with self.subTest(unit=unit):
                text = (TEMPLATES / f"{unit}.container.j2").read_text()
                sections = parse_sections(text)
                self.assertEqual(directive(sections.get("Unit", []), "StartLimitIntervalSec"), "300s")
                self.assertEqual(directive(sections.get("Unit", []), "StartLimitBurst"), "10")
                self.assertIsNone(directive(sections.get("Service", []), "StartLimitIntervalSec"))
                self.assertIsNone(directive(sections.get("Service", []), "StartLimitBurst"))
                self.assertEqual(effective_interval(text), "300000000")
                self.assertFalse(interval_task_fails(effective_interval(text)))

        interval = role_task(INTERVAL_TASK)
        self.assertIn("systemctl show {{ item }} -p StartLimitIntervalUSec --value", interval)
        self.assertIn('loop: "{{ radiobox_guarded_units }}"', interval)
        self.assertIn("300000000", interval_accepted_values())
        for fallback in FALLBACK_VALUES:
            self.assertTrue(interval_task_fails(fallback), fallback)

        burst = role_task(BURST_TASK)
        self.assertIn("systemctl show {{ item }} -p StartLimitBurst --value", burst)
        self.assertIn("failed_when: startlimitburst_check.stdout | trim != '10'", burst)
        self.assertIn('loop: "{{ radiobox_guarded_units }}"', burst)


class MisplacedGuardTests(unittest.TestCase):
    # spec: container-self-healing/misplaced-guard-fails-the-deploy
    def test_service_placed_interval_reads_10s_fails_the_deploy_and_names_the_unit(self):
        task = role_task(INTERVAL_TASK)
        # Per-unit loop: Ansible reports each failure as `(item=<unit>)`, so the
        # operator is told which unit has the misplaced knob.
        self.assertIn('loop: "{{ radiobox_guarded_units }}"', task)
        self.assertIn("{{ item }}", task)
        self.assertNotIn("ignore_errors", task)
        for unit in guarded_units():
            with self.subTest(unit=unit):
                text = (TEMPLATES / f"{unit}.container.j2").read_text()
                broken = misplace_guard(text)
                sections = parse_sections(broken)
                self.assertIsNone(directive(sections["Unit"], "StartLimitIntervalSec"))
                self.assertEqual(directive(sections["Service"], "StartLimitIntervalSec"), "300s")
                observed = effective_interval(broken)
                self.assertEqual(observed, "10000000")
                self.assertTrue(interval_task_fails(observed))
                self.assertFalse(interval_task_fails(effective_interval(text)))


if __name__ == "__main__":
    unittest.main()
