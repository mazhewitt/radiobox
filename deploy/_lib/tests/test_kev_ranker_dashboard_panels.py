"""Run from repo root: python3 -m unittest deploy._lib.tests.test_kev_ranker_dashboard_panels

kev-ranker task 7.3: the on-demand ranking dashboard carries a `ranker_p`
histogram and a `ranker_band` count. Both read the Kev rank events, the
`on-demand ranked` lines with `ranker="kev"`. The panels' regexp stages are run
here (Python `re` and Loki's RE2 agree on this subset) against the rank lines
pinned by crates/radiobox-orchestrator/tests/content_resolution_kev_ranker.rs,
both plain and ANSI-coloured the way tracing writes them to the journal (see
the README's "LogQL matching gotcha").
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
DASHBOARD = REPO_ROOT / "deploy/nas/loki-grafana/grafana/dashboards/radiobox-on-demand-ranking.json"

LINES = [
    # (line, p, band) — shapes from content_resolution_kev_ranker.rs.
    (
        'on-demand ranked: candidate selected rank_path="llm_ranked" chosen_title=PM '
        'confirm_trigger="none" ranker="kev" ranker_choice=PM ranker_p=0.73 '
        'ranker_band="play" ollama_err=None query=the news',
        "0.73",
        "play",
    ),
    (
        'on-demand ranked: candidate selected rank_path="llm_ranked" confirm_trigger="unsure" '
        'ranker="kev" ranker_choice=More or Less: Behind the Stats ranker_p=0.5515 '
        'ranker_band="ask" ollama_err=None',
        "0.5515",
        "ask",
    ),
    (
        'on-demand ranked: refused as unknown_entity rank_path="llm_none" '
        'below_min_plausible=false ranker="kev" ranker_choice=none ranker_p=1 '
        'ranker_band="refuse" ollama_err=None query=the news',
        "1",
        "refuse",
    ),
]
GEMMA_LINE = (
    'on-demand ranked: candidate selected rank_path="llm_ranked" chosen_title=PM '
    'confirm_trigger="none" llm_reason=None ollama_err=None query=the news'
)


def ansi(line: str) -> str:
    """tracing-subscriber's coloured field rendering: key, dimmed `=`, value."""
    return re.sub(r"(\w+)=", "\x1b[3m\\1\x1b[0m\x1b[2m=\x1b[0m", line)


def panel(title_word: str) -> dict:
    panels = [p for p in json.loads(DASHBOARD.read_text())["panels"] if title_word in p["title"]]
    assert len(panels) == 1, f"expected one panel titled with {title_word}, got {len(panels)}"
    return panels[0]


def stages(expr: str) -> tuple[list[str], list[str]]:
    """The `|=`/`|~` filters and `| regexp` patterns of a LogQL expression."""
    filters = re.findall(r"\|[=~] `([^`]*)`", expr)
    regexps = re.findall(r"\| regexp `([^`]*)`", expr)
    return filters, regexps


def run(expr: str, line: str) -> dict[str, str] | None:
    for op, f in re.findall(r"\|([=~]) `([^`]*)`", expr):
        if (op == "=" and f not in line) or (op == "~" and not re.search(f, line)):
            return None
    _filters, regexps = stages(expr)
    labels: dict[str, str] = {}
    for r in regexps:
        m = re.search(r, line)
        if m:
            labels.update(m.groupdict())
    return labels


class KevRankerDashboardPanelTests(unittest.TestCase):
    def assert_loki_target(self, p: dict) -> str:
        self.assertEqual(p["datasource"], {"type": "loki", "uid": "radiobox-loki"})
        (target,) = p["targets"]
        self.assertEqual(target["datasource"]["uid"], "radiobox-loki")
        expr = target["expr"]
        self.assertIn('{unit="radiobox-orchestrator.service"} |= `on-demand ranked`', expr)
        return expr

    def test_ranker_p_histogram_unwraps_the_probability_of_kev_lines(self):
        p = panel("ranker_p")
        self.assertEqual(p["type"], "histogram")
        expr = self.assert_loki_target(p)
        self.assertIn("| unwrap ranker_p", expr)
        for line, prob, band in LINES:
            for shape in (line, ansi(line)):
                labels = run(expr, shape)
                self.assertIsNotNone(labels, shape)
                self.assertEqual(labels.get("ranker_p"), prob, repr(shape))
                self.assertEqual(labels.get("ranker_band"), band, repr(shape))
        self.assertIsNone(run(expr, GEMMA_LINE))
        self.assertIsNone(run(expr, ansi(GEMMA_LINE)))

    def test_ranker_band_panel_counts_kev_lines_by_band(self):
        p = panel("ranker_band")
        expr = self.assert_loki_target(p)
        self.assertIn("sum by (ranker_band) (count_over_time(", expr)
        for line, _prob, band in LINES:
            for shape in (line, ansi(line)):
                labels = run(expr, shape)
                self.assertIsNotNone(labels, shape)
                self.assertEqual(labels.get("ranker_band"), band, repr(shape))
        self.assertIsNone(run(expr, GEMMA_LINE))
        self.assertIsNone(run(expr, ansi(GEMMA_LINE)))


if __name__ == "__main__":
    unittest.main()
