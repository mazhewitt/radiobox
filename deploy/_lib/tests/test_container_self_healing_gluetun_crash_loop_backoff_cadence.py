"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_container_self_healing_gluetun_crash_loop_backoff_cadence

A genuinely unrecoverable gluetun backs off instead of thrashing the bbc netns.

Reads the rendered-from template's directives and replays systemd's own restart
backoff formula (systemd >= 254, src/core/service.c service_restart_usec_next):

    delay(n) = min(RestartSec * (RestartMaxDelaySec / RestartSec) ** (n / (RestartSteps)),
                   RestartMaxDelaySec)

against both failure shapes the scenario names -- a container that exits
seconds after start, and one that is killed by the health path after
HealthStartPeriod + HealthRetries x HealthInterval -- and checks that the
StartLimit* storm guard in [Unit] can never trip, so the unit is never capped
into `failed`.

Dependency-free (textual parse) like the neighbouring deploy tests.
"""

from __future__ import annotations

import unittest

from deploy._lib.tests.test_gluetun_restart_backoff import (
    GLUETUN_UNIT,
    directive,
    parse_sections,
    to_seconds,
)

# Scenario values.
EXPECTED_RESTART_SEC = 5
EXPECTED_STEPS = 6
EXPECTED_CEILING_SECS = 3600
EXPECTED_START_LIMIT_SECS = 300

# A fast crash: the container dies this long after systemd starts it.
FAST_CRASH_UPTIME_SECS = 1
# Enough restarts to reach the ceiling and stay there for a while.
SIMULATED_RESTARTS = 40


def backoff_delays(base: int, steps: int, ceiling: int, count: int) -> list[float]:
    """Delay systemd waits before restart n (n counted from 0)."""
    delays = []
    for n in range(count):
        if steps <= 0 or ceiling <= base:
            delays.append(float(base))
            continue
        exponent = min(n, steps) / steps
        delays.append(min(base * (ceiling / base) ** exponent, float(ceiling)))
    return delays


def start_times(delays: list[float], uptime: float) -> list[float]:
    """Unit start timestamps for a container that fails `uptime` after each start."""
    t = 0.0
    starts = [t]
    for delay in delays:
        t += uptime + delay
        starts.append(t)
    return starts


def max_starts_in_window(starts: list[float], window: float) -> int:
    best = 0
    for i, s in enumerate(starts):
        best = max(best, sum(1 for x in starts[i:] if x - s < window))
    return best


class GluetunCrashLoopBackoffCadenceTests(unittest.TestCase):
    def setUp(self) -> None:
        sections = parse_sections(GLUETUN_UNIT.read_text())
        self.unit = sections.get("Unit", [])
        self.container = sections.get("Container", [])
        self.service = sections.get("Service", [])
        self.base = to_seconds(directive(self.service, "RestartSec"))
        self.steps = int(directive(self.service, "RestartSteps") or 0)
        self.ceiling = to_seconds(directive(self.service, "RestartMaxDelaySec") or "0")
        self.limit_interval = to_seconds(directive(self.unit, "StartLimitIntervalSec") or "0")
        self.limit_burst = int(directive(self.unit, "StartLimitBurst") or 0)
        health_start = to_seconds(directive(self.container, "HealthStartPeriod"))
        interval = to_seconds(directive(self.container, "HealthInterval"))
        retries = int(directive(self.container, "HealthRetries"))
        self.health_kill_uptime = health_start + retries * interval

    # spec: container-self-healing/fast-crash-loop-backs-off-instead-of-thrashing
    def test_unrecoverable_gluetun_backs_off_geometrically_and_is_never_capped(self):
        # THEN: the scenario's exact backoff knobs.
        self.assertEqual(self.base, EXPECTED_RESTART_SEC, "RestartSec=5")
        self.assertEqual(self.steps, EXPECTED_STEPS, "RestartSteps=6")
        self.assertEqual(self.ceiling, EXPECTED_CEILING_SECS, "RestartMaxDelaySec=1h")

        delays = backoff_delays(self.base, self.steps, self.ceiling, SIMULATED_RESTARTS)
        # AND the first retry is still 5s.
        self.assertEqual(delays[0], 5.0)
        # THEN the delay grows geometrically (constant ratio) up to the 1h ceiling.
        ratios = [delays[i + 1] / delays[i] for i in range(self.steps)]
        for r in ratios:
            self.assertGreater(r, 1.0)
            self.assertAlmostEqual(r, ratios[0], places=6)
        self.assertAlmostEqual(delays[self.steps], 3600.0, places=6)
        self.assertTrue(all(d <= 3600.0 for d in delays))
        self.assertEqual(delays[-1], 3600.0, "keeps retrying at the ceiling")

        # AND the storm guard lives in [Unit] at 5min (StartLimitIntervalUSec=5min),
        # not in [Service] where systemd ignores it and falls back to 10s.
        self.assertEqual(self.limit_interval, EXPECTED_START_LIMIT_SECS)
        self.assertIsNone(directive(self.service, "StartLimitIntervalSec"))
        self.assertGreater(self.limit_burst, 0)

        # Restart=always: both a crash exit and a HealthOnFailure=kill restart.
        self.assertEqual(directive(self.service, "Restart"), "always")
        self.assertEqual(directive(self.container, "HealthOnFailure"), "kill")

        # WHEN fast crash (exits shortly after start) OR running-but-degraded
        # (health-killed): neither loop reaches StartLimitBurst starts in the
        # StartLimitIntervalSec window, so the unit is never capped into `failed`
        # and keeps retrying at the backed-off cadence.
        for label, uptime in (
            ("fast crash", FAST_CRASH_UPTIME_SECS),
            ("health-driven recreate", self.health_kill_uptime),
        ):
            with self.subTest(label):
                starts = start_times(delays, uptime)
                self.assertLess(
                    max_starts_in_window(starts, self.limit_interval),
                    self.limit_burst,
                    f"{label}: the storm guard would cap the unit into failed",
                )
                gaps = [b - a for a, b in zip(starts, starts[1:])]
                self.assertTrue(
                    all(g2 >= g1 - 1e-6 for g1, g2 in zip(gaps, gaps[1:])),
                    f"{label}: restart cadence must be throttled by the backoff",
                )


if __name__ == "__main__":
    unittest.main()
