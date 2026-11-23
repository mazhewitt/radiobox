"""Run from repo root: python3 -m unittest deploy._lib.tests.test_log_aggregation_shipping_contract

Textual contract for the Pi -> NAS Loki log-shipping path (log-aggregation
capability): the Alloy config's unit/host labelling of the whole journal, and
the wake confidence dashboard's regexp against the line the satellite really
emits.
pyyaml is unavailable, so like the sibling tests this parses text; comments are
stripped so a comment cannot satisfy an assertion.
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ALLOY_CONFIG = REPO_ROOT / "deploy/ansible/roles/env_rendering/templates/config.alloy.j2"
WAKE_DASHBOARD = REPO_ROOT / "deploy/nas/loki-grafana/grafana/dashboards/wake-confidence.json"
WAKE_TURN = REPO_ROOT / "satellite/src/wake_turn.py"


def _strip_comments(text: str, marker: str) -> str:
    return "\n".join(line.split(marker, 1)[0] for line in text.splitlines())


def _alloy_block(text: str, header: str) -> str:
    """Body of `header { ... }` with nested braces balanced."""
    start = text.index(header)
    i = text.index("{", start)
    depth = 0
    for j in range(i, len(text)):
        if text[j] == "{":
            depth += 1
        elif text[j] == "}":
            depth -= 1
            if depth == 0:
                return text[i + 1 : j]
    raise AssertionError(f"unbalanced block {header}")


class JournalStreamsLabelledByUnitAndHost(unittest.TestCase):
    def setUp(self) -> None:
        self.config = _strip_comments(ALLOY_CONFIG.read_text(), "//")

    # spec: log-aggregation/a-non-wakeword-unit-s-logs-are-queryable-by-unit
    def test_relabel_promotes_systemd_unit_and_hostname_to_labels(self) -> None:
        relabel = _alloy_block(self.config, 'loki.relabel "journal"')
        rules = re.findall(
            r'rule\s*\{\s*source_labels\s*=\s*\["([^"]+)"\]\s*target_label\s*=\s*"([^"]+)"\s*\}',
            relabel,
        )
        self.assertIn(("__journal__systemd_unit", "unit"), rules)
        self.assertIn(("__journal__hostname", "host"), rules)

    # spec: log-aggregation/a-non-wakeword-unit-s-logs-are-queryable-by-unit
    def test_whole_journal_is_tailed_with_the_rules_applied_in_source(self) -> None:
        source = _alloy_block(self.config, 'loki.source.journal "system"')
        self.assertRegex(source, r'path\s*=\s*"/var/log/journal"')
        # No `matches` filter: every unit, not only the wakeword, is shipped.
        self.assertNotRegex(source, r"\bmatches\s*=")
        self.assertRegex(source, r"relabel_rules\s*=\s*loki\.relabel\.journal\.rules")
        self.assertRegex(source, r"forward_to\s*=\s*\[loki\.write\.nas\.receiver\]")


class WakeConfidenceDashboardExtractsTheEmittedValue(unittest.TestCase):
    # spec: log-aggregation/filter-wake-events-by-confidence
    def test_dashboard_regexp_extracts_confidence_from_the_satellite_line(self) -> None:
        dashboard = json.loads(WAKE_DASHBOARD.read_text())
        exprs = [
            target["expr"]
            for panel in dashboard["panels"]
            for target in panel.get("targets", [])
            if "confidence" in target.get("expr", "")
        ]
        self.assertTrue(exprs)
        expr = exprs[0]
        self.assertIn('unit="radiobox-wakeword.service"', expr)
        line_filter = re.search(r'\|= "([^"]+)"', expr).group(1)
        pattern = re.search(r'\| regexp "((?:[^"\\]|\\.)*)"', expr).group(1)
        self.assertRegex(expr, r"\| unwrap confidence \[")

        source = WAKE_TURN.read_text()
        fmt = re.search(r'"(wake detected [^"]*confidence=[^"]*)"', source).group(1)
        for score, expected in ((0.8123, "0.812"), (0.5, "0.500")):
            line = fmt % ("hey_radio", score, 4000)
            self.assertIn(line_filter, line)
            match = re.search(pattern, line)
            self.assertIsNotNone(match, line)
            # Extracted as a number, so a threshold filter / graph can use it.
            self.assertEqual(match.group("confidence"), expected)
            self.assertGreaterEqual(float(match.group("confidence")), 0.0)


if __name__ == "__main__":
    unittest.main()
