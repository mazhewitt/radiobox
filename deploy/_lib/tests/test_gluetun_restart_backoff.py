"""Run from repo root: python3 -m unittest deploy._lib.tests.test_gluetun_restart_backoff

Structural guard for the gluetun restart-storm policy.

Captured live 2026-07-31: a lapsed NordVPN subscription made every OpenVPN
auth attempt fail. The unit did NOT settle -- it logged 1038 AUTH_FAILED in a
single day and reached NRestarts=77, still climbing, while systemd reported
`active (running)` throughout.

The unit's own comment claimed the opposite, naming this exact case ("a
genuinely fast-crashing gluetun (e.g. revoked credentials) settles in `failed`
rather than thrashing"). That guarantee was never met, because bad credentials
are NOT a fast crash: the container starts fine and serves its healthcheck
port while OpenVPN loops internally on SIGUSR1[soft,auth-failure]. What drives
the restarts is the health-kill path, at a measured ~191s cadence -- and
StartLimitBurst=10 inside StartLimitIntervalSec=300s can only ever see ~1.6
restarts in its window, so the guard could never fire.

The fix is geometric restart backoff (systemd >= 254; both the Pi and the
Fusion VM run 257). It throttles the OUTER recreate loop, and with it the
inner OpenVPN retry loop -- OpenVPN only retries while the container is alive,
so collapsing the container's duty cycle from ~97% to ~5% takes auth attempts
from ~6200/day to ~380/day. A transient wedge still recovers on the first
short retry, and unlike a hard cap the unit always self-heals with no manual
`systemctl reset-failed`.

Kept dependency-free (textual parse, no pyyaml) to match the other deploy
tests run via `python3 -m unittest discover`.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]

GLUETUN_UNIT = (
    REPO_ROOT
    / "deploy/ansible/roles/quadlet_install/templates/radiobox-gluetun.container.j2"
)

# The measured health-kill cadence on the Pi (HealthStartPeriod=120s plus
# HealthRetries=3 x HealthInterval=30s). Backoff is only meaningful if its
# ceiling is well clear of this -- otherwise the recreate loop still sets the
# pace and nothing is throttled.
HEALTH_RECREATE_CADENCE_SECS = 191


def parse_sections(text: str) -> dict[str, list[str]]:
    """Split a systemd/Quadlet unit into {section: [directive lines]}.

    Comments and blank lines are dropped. Section membership is the whole
    point of this test -- systemd only honours StartLimit* in [Unit], and
    Restart* in [Service] -- so the parser deliberately keeps them apart
    rather than flattening the file.
    """
    sections: dict[str, list[str]] = {}
    current = ""
    for raw in text.splitlines():
        line = raw.strip()
        if not line or line.startswith("#"):
            continue
        if line.startswith("[") and line.endswith("]"):
            current = line[1:-1]
            sections.setdefault(current, [])
            continue
        if current:
            sections[current].append(line)
    return sections


def directive(lines: list[str], key: str) -> str | None:
    for line in lines:
        if line.startswith(f"{key}="):
            return line.split("=", 1)[1].strip()
    return None


def to_seconds(value: str) -> int:
    """Parse the systemd time spans we actually use (e.g. `1h`, `30min`, `5`)."""
    match = re.fullmatch(r"(\d+)\s*(h|hr|min|m|s|sec)?", value.strip())
    if not match:
        raise AssertionError(f"unparseable systemd time span: {value!r}")
    amount = int(match.group(1))
    unit = match.group(2) or "s"
    factor = {"h": 3600, "hr": 3600, "min": 60, "m": 60, "s": 1, "sec": 1}[unit]
    return amount * factor


class GluetunRestartBackoffTests(unittest.TestCase):
    def setUp(self) -> None:
        self.assertTrue(GLUETUN_UNIT.exists(), f"missing gluetun unit: {GLUETUN_UNIT}")
        self.sections = parse_sections(GLUETUN_UNIT.read_text())
        self.unit = self.sections.get("Unit", [])
        self.service = self.sections.get("Service", [])

    def test_start_limit_stays_in_the_unit_section(self):
        # systemd reads StartLimitIntervalSec/StartLimitBurst ONLY from [Unit].
        # Under [Service] they are silently ignored and the unit falls back to
        # DefaultStartLimitIntervalSec, which with a short RestartSec can never
        # be exceeded. This is load-bearing enough that the unit carries a
        # comment about it; pin it so a tidy-up cannot quietly relocate them.
        for key in ("StartLimitIntervalSec", "StartLimitBurst"):
            self.assertIsNotNone(
                directive(self.unit, key),
                f"{key} must be in [Unit] -- systemd ignores it under [Service]",
            )
            self.assertIsNone(
                directive(self.service, key),
                f"{key} must NOT be in [Service] -- it is silently ignored there",
            )

    def test_restart_policy_is_unconditional(self):
        # A VPN container the whole bbc netns depends on should come back even
        # on a clean (rc 0) exit.
        self.assertEqual(
            directive(self.service, "Restart"),
            "always",
            "gluetun must restart even on a clean exit -- the bbc netns depends on it",
        )

    def test_backoff_is_configured(self):
        # The regression this file exists for: without geometric backoff the
        # unit retried a permanently-failing tunnel forever at a fixed ~191s
        # beat, hammering Nord's auth endpoint and tearing down six dependent
        # units on every cycle.
        for key in ("RestartSteps", "RestartMaxDelaySec"):
            self.assertIsNotNone(
                directive(self.service, key),
                f"{key} must be set so a permanently-failing tunnel backs off "
                "instead of retrying forever at a fixed rate",
            )
        steps = int(directive(self.service, "RestartSteps"))
        self.assertGreater(steps, 1, "RestartSteps must actually step (>1)")

    def test_backoff_starts_fast_so_transients_still_recover_quickly(self):
        # Backoff must not punish an ordinary blip: the FIRST retry stays short
        # so a transient wedge recovers in seconds, exactly as it does today.
        base = to_seconds(directive(self.service, "RestartSec"))
        self.assertLessEqual(
            base,
            15,
            "RestartSec must stay short so a transient wedge recovers quickly",
        )

    def test_backoff_ceiling_outpaces_the_health_recreate_cadence(self):
        # If the ceiling were near the ~191s health-kill cadence the outer loop
        # would still set the pace and nothing would be throttled. Require a
        # ceiling at least 10x that cadence for a meaningful duty-cycle cut.
        ceiling = to_seconds(directive(self.service, "RestartMaxDelaySec"))
        self.assertGreaterEqual(
            ceiling,
            HEALTH_RECREATE_CADENCE_SECS * 10,
            "RestartMaxDelaySec must be well clear of the ~191s health-kill "
            "cadence, or the recreate loop still sets the pace",
        )


if __name__ == "__main__":
    unittest.main()
