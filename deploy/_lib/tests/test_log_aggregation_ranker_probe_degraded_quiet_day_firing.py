"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_log_aggregation_ranker_probe_degraded_quiet_day_firing

Replays a quiet day (probe lines only, no on-demand query at all) through the
provisioned ranker-probe-degraded rule at every 5-minute evaluation, the way
Grafana would, and checks when it first fires relative to the first degraded
probe. Reuses the rule evaluator of the neighbouring firing-evaluation test.
"""

from __future__ import annotations

import unittest

from deploy._lib.tests.test_log_aggregation_alert_rule_firing_evaluation import (
    ALERTING_DIR,
    NOW,
    evaluate_rule,
)
from deploy._lib.tests.test_log_aggregation_rank_fallback_rule_evaluation import ESC_EQ


RULE_FILE = ALERTING_DIR / "ranker-probe-degraded.yml"
UID = "ranker-probe-degraded-30m"
ORCH = {"job": "systemd-journal", "unit": "radiobox-orchestrator.service"}
PROBE_INTERVAL_S = 900.0  # RADIOBOX_RANKER_PROBE_INTERVAL_SECS
EVAL_INTERVAL_S = 300.0  # the rule group's `interval: 5m`

# crates/radiobox-orchestrator/src/ranker_probe.rs: the info! and warn! lines,
# ANSI-coloured around `=` as the orchestrator writes them.
PROBE_OK = f" INFO ranker_probe: ranker liveness probe ok index{ESC_EQ}0"
PROBE_DEGRADED = (
    " WARN ranker_probe: ranker liveness probe DEGRADED — ambiguous on-demand"
    " queries are falling back to deterministic scoring"
    f' reason{ESC_EQ}"ollama unreachable"'
)


def probes_seen_at(eval_t: float, first_degraded_t: float) -> list:
    """Probe lines emitted up to `eval_t`, re-based so `eval_t` is NOW.

    Healthy probes every 15 min up to the first degraded one, degraded ever
    after. No on-demand query lines anywhere.
    """
    rows = []
    t = first_degraded_t - 8 * PROBE_INTERVAL_S
    while t <= eval_t:
        line = PROBE_DEGRADED if t >= first_degraded_t else PROBE_OK
        rows.append((NOW - (eval_t - t), ORCH, line))
        t += PROBE_INTERVAL_S
    return rows


class RankerProbeDegradedQuietDayFiring(unittest.TestCase):
    # spec: log-aggregation/ollama-is-dead-and-nobody-has-spoken-to-the-box
    def test_dead_ollama_fires_15_to_20_min_after_first_degraded_probe_with_no_turns(self) -> None:
        first_degraded = 0.0
        # Every phase of the 5-minute evaluation clock relative to the probe.
        for phase in range(0, int(EVAL_INTERVAL_S), 30):
            with self.subTest(phase=phase):
                first_fire = None
                e = first_degraded - 2 * PROBE_INTERVAL_S + phase
                while e <= first_degraded + 2 * PROBE_INTERVAL_S:
                    rows = probes_seen_at(e, first_degraded)
                    # Quiet day: nothing but probe lines in the stream.
                    self.assertTrue(all("liveness probe" in r[2] for r in rows))
                    fired = evaluate_rule(RULE_FILE, UID, rows)
                    if fired and first_fire is None:
                        first_fire = e
                    if first_fire is not None:
                        # Window holds a degraded probe and no healthy one.
                        in_window = [r[2] for r in rows if NOW - 1800 < r[0] <= NOW]
                        self.assertIn(PROBE_DEGRADED, in_window)
                        self.assertNotIn(PROBE_OK, in_window)
                        self.assertTrue(fired, f"stopped firing at {e}")
                    e += EVAL_INTERVAL_S
                self.assertIsNotNone(first_fire, "rule never fired")
                delay = first_fire - first_degraded
                # Fires only once the next probe is also degraded ...
                self.assertGreaterEqual(delay, PROBE_INTERVAL_S)
                # ... at the first evaluation after it: 15 to 20 min.
                self.assertLess(delay, PROBE_INTERVAL_S + EVAL_INTERVAL_S)
                self.assertGreaterEqual(delay, 15 * 60)
                self.assertLessEqual(delay, 20 * 60)


if __name__ == "__main__":
    unittest.main()
