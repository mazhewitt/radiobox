"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_log_aggregation_rank_fallback_rule_evaluation

Evaluates the provisioned ranker alert rules against synthetic journals built
from the exact `on-demand ranked` / probe lines the orchestrator emits (pinned
by crates/radiobox-orchestrator/tests/level4_http_e2e.rs and
tests/ranker_liveness_probe.rs), the way Loki + Grafana would: each Loki leg
counts the lines that pass every line filter inside the rule's window, a
`replaceNN` reduce turns NoData into 0, and a NoData condition falls to the
rule's `noDataState`. Also guards that the archive-freshness rules are
provisioned live without depending on any contact point.

Dependency-free and textual like the neighbouring deploy/_lib tests (no pyyaml).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ALERTING_DIR = REPO_ROOT / "deploy/nas/loki-grafana/grafana/provisioning/alerting"
RANK_FALLBACK_RULE = ALERTING_DIR / "rank-fallback.yml"
RANKER_PROBE_RULE = ALERTING_DIR / "ranker-probe-degraded.yml"
ARCHIVE_RULE = ALERTING_DIR / "nas-archive-freshness.yml"

ORCH_UNIT = "radiobox-orchestrator.service"
NOW = 1_794_490_000.0
HOUR = 3600.0

# The orchestrator's tracing output is ANSI-coloured: escapes sit around `=`.
ESC_EQ = "\x1b[2m=\x1b[0m"


def _ranked(rank_path: str, message: str, extra: str = "") -> str:
    return (
        f"\x1b[32m INFO\x1b[0m radiobox_orchestrator::on_demand: {message} "
        f'rank_path{ESC_EQ}"{rank_path}"{extra} query{ESC_EQ}some query'
    )


SELECTED = "on-demand ranked: candidate selected"
REFUSED = "on-demand ranked: refused as unknown_entity"
FAIL_NO_OPINION = _ranked(
    "fallback_no_opinion", SELECTED, f' confirm_trigger{ESC_EQ}"no_opinion"'
)
FAIL_LOW_CONF = _ranked("fallback_low_confidence", REFUSED)
FAIL_INVALID = _ranked("llm_invalid", REFUSED)
OK_RANKED = _ranked("llm_ranked", SELECTED, f' confirm_trigger{ESC_EQ}"none"')
OK_NONE = _ranked("llm_none", REFUSED)
DET_CLEAR = _ranked("deterministic_clear", "on-demand ranked: deterministic clear")

PROBE_OK = "\x1b[32m INFO\x1b[0m radiobox_orchestrator::ranker_probe: ranker liveness probe ok"


def _rule_blocks(path: Path) -> list[str]:
    text = path.read_text()
    return re.findall(r"(?ms)^\s*-\s*uid:\s*\S+\s*$.*?(?=^\s*-\s*uid:|\Z)", text)


def _legs(block: str) -> dict[str, dict[str, str]]:
    """refId -> datasourceUid / type / expression / mode / from / expr."""
    out: dict[str, dict[str, str]] = {}
    lines = block.splitlines()
    current: dict[str, str] | None = None
    for i, line in enumerate(lines):
        m = re.match(r"^\s+- refId: (\w+)$", line)
        if m:
            current = {}
            out[m.group(1)] = current
            continue
        if current is None:
            continue
        st = line.strip()
        for key in ("datasourceUid", "type", "expression", "mode", "from"):
            if st.startswith(key + ":"):
                current[key] = st.split(":", 1)[1].strip()
        if st.startswith("expr:"):
            indent = len(line) - len(line.lstrip())
            body: list[str] = []
            for cont in lines[i + 1:]:
                if not cont.strip() or len(cont) - len(cont.lstrip()) <= indent:
                    break
                body.append(cont.strip())
            current["expr"] = " ".join(body)
    return out


def evaluate(path: Path, journal: list[tuple[float, str, str]]) -> bool:
    """True when the file's single rule would be in a non-normal state.

    journal rows are (unix seconds, systemd unit, line). Supported Loki leg
    shape: sum(count_over_time({unit="U"} (|= `lit` | |~ `re`)* [W])).
    """
    blocks = _rule_blocks(path)
    assert len(blocks) == 1, f"{path.name}: expected one rule, got {len(blocks)}"
    block = blocks[0]
    nodata = re.search(r"(?m)^\s*noDataState:\s*(\S+)\s*$", block).group(1)
    cond_ref = re.search(r"(?m)^\s*condition:\s*(\S+)\s*$", block).group(1)
    legs = _legs(block)
    values: dict[str, float | None] = {}
    for ref, d in legs.items():
        if d.get("datasourceUid") != "radiobox-loki":
            continue
        expr = d["expr"]
        m = re.fullmatch(
            r'sum\(count_over_time\(\{unit="([^"]+)"\}((?: \|[=~] `[^`]*`)*) \[(\d+)([hms])\]\)\)',
            expr,
        )
        assert m, f"leg {ref}: unsupported shape {expr!r}"
        unit, pipeline = m.group(1), m.group(2)
        filters = re.findall(r"\|([=~]) `([^`]*)`", pipeline)
        # An instant Loki query counts over the LogQL range, not over the
        # rule's relativeTimeRange, so the `[W]` decides which lines count.
        window = float(m.group(3)) * {"h": HOUR, "m": 60.0, "s": 1.0}[m.group(4)]
        hits = 0
        for t, u, line in journal:
            if u != unit or not (NOW - window < t <= NOW):
                continue
            if all(
                (lit in line) if op == "=" else re.search(lit, line) is not None
                for op, lit in filters
            ):
                hits += 1
        values[ref] = float(hits) if hits else None  # Loki: NoData, not 0
    for ref, d in legs.items():
        if d.get("type") == "reduce":
            v = values.get(d["expression"])
            if v is None and d.get("mode") == "replaceNN":
                v = 0.0
            values[ref] = v
    cond = legs[cond_ref]
    assert cond.get("type") == "math", cond
    refs = re.findall(r"\$(\w+)", cond["expression"])
    if any(values.get(r) is None for r in refs):
        return nodata != "OK"
    py = re.sub(r"\$(\w+)", lambda mm: repr(values[mm.group(1)]), cond["expression"])
    py = py.replace("&&", " and ").replace("||", " or ")
    return bool(eval(py, {"__builtins__": {}}, {}))


def orch(lines: list[str], spacing_h: float = 1.0) -> list[tuple[float, str, str]]:
    return [(NOW - (i + 1) * spacing_h * HOUR, ORCH_UNIT, l) for i, l in enumerate(lines)]


class RankFallbackRuleEvaluation(unittest.TestCase):
    def fires(self, journal: list[tuple[float, str, str]]) -> bool:
        return evaluate(RANK_FALLBACK_RULE, journal)

    # spec: log-aggregation/a-dead-ranker-becomes-visible-within-a-day
    def test_dead_ranker_fires_within_a_day_on_three_failures(self) -> None:
        # Every failure rank_path the dead ranker can log, 3+ within 24 h.
        self.assertTrue(self.fires(orch([FAIL_NO_OPINION, FAIL_LOW_CONF, FAIL_INVALID])))
        for fail in (FAIL_NO_OPINION, FAIL_LOW_CONF, FAIL_INVALID):
            with self.subTest(line=fail):
                self.assertTrue(self.fires(orch([fail] * 3, spacing_h=7.0)))
        # Not a rule that is paused: firing state is reachable in Grafana.
        self.assertRegex(RANK_FALLBACK_RULE.read_text(), r"(?m)^\s*isPaused:\s*false\s*$")

    # spec: log-aggregation/a-dead-ranker-becomes-visible-within-a-day
    def test_failures_older_than_the_24h_window_do_not_count(self) -> None:
        self.assertFalse(self.fires(orch([FAIL_INVALID] * 3, spacing_h=12.0)))

    # spec: log-aggregation/healthy-operation-does-not-fire
    def test_healthy_operation_with_any_llm_success_does_not_fire(self) -> None:
        failures = [FAIL_NO_OPINION, FAIL_LOW_CONF, FAIL_INVALID, FAIL_INVALID]
        for success in (OK_RANKED, OK_NONE):
            with self.subTest(success=success):
                self.assertFalse(self.fires(orch(failures + [success])))

    # spec: log-aggregation/low-traffic-does-not-false-positive
    def test_low_traffic_all_failures_does_not_fire(self) -> None:
        for n in (0, 1, 2):
            with self.subTest(failures=n):
                self.assertFalse(self.fires(orch([FAIL_NO_OPINION] * n)))

    # spec: log-aggregation/deterministic-clear-turns-are-excluded
    def test_deterministic_clear_turns_neither_mask_nor_dilute(self) -> None:
        journal = orch([DET_CLEAR] * 10 + [FAIL_NO_OPINION, FAIL_LOW_CONF, FAIL_INVALID], 1.5)
        self.assertTrue(self.fires(journal))
        # ...and on their own they are not counted as failures either.
        self.assertFalse(self.fires(orch([DET_CLEAR] * 10)))


class RankerProbeHealthyEvaluation(unittest.TestCase):
    # spec: log-aggregation/a-healthy-ranker-does-not-fire-the-rule
    def test_all_probes_ok_with_degraded_query_empty_stays_normal(self) -> None:
        self.assertRegex(RANKER_PROBE_RULE.read_text(), r"(?m)^\s*noDataState:\s*OK\s*$")
        journal = [(NOW - i * 300.0, ORCH_UNIT, PROBE_OK) for i in range(6)]
        self.assertFalse(evaluate(RANKER_PROBE_RULE, journal))
        # Fully empty window (no lines at all) is normal too, not NoData-alerting.
        self.assertFalse(evaluate(RANKER_PROBE_RULE, []))


class ArchiveFreshnessDeliveryIndependence(unittest.TestCase):
    # spec: log-aggregation/archive-freshness-alert-delivery-is-alert-state-until-a-contact-point-exists
    def test_rules_are_live_and_do_not_depend_on_a_contact_point(self) -> None:
        text = ARCHIVE_RULE.read_text()
        blocks = _rule_blocks(ARCHIVE_RULE)
        self.assertEqual(len(blocks), 3)
        for block in blocks:
            uid = re.search(r"uid:\s*(\S+)", block).group(1)
            with self.subTest(rule=uid):
                # Provisioned unpaused with a firing condition: the state shows
                # on Grafana's Alerting page whether or not anything notifies.
                self.assertRegex(block, r"(?m)^\s*isPaused:\s*false\s*$")
                self.assertRegex(block, r"(?m)^\s*condition:\s*\w+\s*$")
        # Rule provisioning names no receiver / notification wiring, so the
        # absence of a contact point cannot stop it from being provisioned.
        body = "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("#"))
        for key in ("notification_settings", "receiver:", "contactPoints", "policies"):
            self.assertNotIn(key, body)


if __name__ == "__main__":
    unittest.main()
