"""Run from repo root:
python3 -m unittest deploy._lib.tests.test_log_aggregation_alert_rule_firing_evaluation

Evaluates individual provisioned alert rules (selected by uid inside a
multi-rule file) against synthetic Loki streams built from the exact lines the
producers emit, the way Loki + Grafana would. Reuses the leg parser of
test_log_aggregation_rank_fallback_rule_evaluation and adds the
`max_over_time(... | logfmt | unwrap F [W])` leg shape the archive-stale rule
uses. Also checks the ranking rule + dashboard are carried by the deploy tree.

Dependency-free and textual like the neighbouring deploy/_lib tests (no pyyaml).
"""

from __future__ import annotations

import json
import re
import unittest
from pathlib import Path

from deploy._lib.tests.test_log_aggregation_rank_fallback_rule_evaluation import (
    ESC_EQ,
    FAIL_INVALID,
    FAIL_LOW_CONF,
    FAIL_NO_OPINION,
    OK_RANKED,
    RANK_FALLBACK_RULE,
    ARCHIVE_RULE,
    ALERTING_DIR,
    HOUR,
    NOW,
    REPO_ROOT,
    _legs,
    _ranked,
    _rule_blocks,
    evaluate,
    orch,
)


LOKI_GRAFANA = REPO_ROOT / "deploy/nas/loki-grafana"
VPN_RULE = ALERTING_DIR / "vpn-geo-blocked.yml"
DEPLOY_SCRIPT = REPO_ROOT / "deploy/nas/deploy-loki-grafana.sh"
RANKING_DASHBOARD = LOKI_GRAFANA / "grafana/dashboards/radiobox-on-demand-ranking.json"
RESOLVER_UNIT = "radiobox-resolver.service"

# A stream row: (unix seconds, label set, line).
Row = tuple[float, dict[str, str], str]

# The phonetic-confirm line pinned by level4_http_e2e.rs
# on_demand_rank_path_log_contract_is_unchanged.
OK_RANKED_PHONETIC = _ranked(
    "llm_ranked",
    "on-demand ranked: candidate selected",
    f' confirm_trigger{ESC_EQ}"phonetic"',
)


def _heartbeat(age_s: int) -> str:
    # export-spans.sh push_heartbeat()
    return f"nas_archive.heartbeat archive=spans newest_span_age_s={age_s} tick_ok=1"


def _span(stage: str, attrs: dict) -> str:
    # resolver/src/span.ts withSpan(): pino writes compact JSON.
    return json.dumps(
        {
            "level": 30,
            "ts": "2026-11-23T10:00:00.000Z",
            "schema": "radiobox.span/v1",
            "turn_id": "t1",
            "component": "resolver",
            "stage": stage,
            "t_start_unix_ns": 1,
            "dur_ms": 3,
            "ok": False,
            "attrs": attrs,
        },
        separators=(",", ":"),
    )


def _block(path: Path, uid: str) -> str:
    for b in _rule_blocks(path):
        if re.search(rf"(?m)^\s*-\s*uid:\s*{re.escape(uid)}\s*$", b):
            return b
    raise AssertionError(f"{path.name}: no rule {uid}")


def _matches(selector: str, labels: dict[str, str]) -> bool:
    return all(labels.get(k) == v for k, v in re.findall(r'(\w+)="([^"]*)"', selector))


def evaluate_rule(path: Path, uid: str, rows: list[Row]) -> bool:
    """True when rule `uid` would be in a non-normal state over `rows`."""
    block = _block(path, uid)
    nodata = re.search(r"(?m)^\s*noDataState:\s*(\S+)\s*$", block).group(1)
    cond_ref = re.search(r"(?m)^\s*condition:\s*(\S+)\s*$", block).group(1)
    legs = _legs(block)
    values: dict[str, float | None] = {}
    for ref, d in legs.items():
        if d.get("datasourceUid") != "radiobox-loki":
            continue
        expr = re.sub(r"\s+", " ", d["expr"])
        count = re.fullmatch(
            r"sum\(count_over_time\((\{[^}]*\})((?: \|[=~] (?:`[^`]*`|\"[^\"]*\"))*) ?\[(\d+)([hms])\]\)\)",
            expr,
        )
        unwrap = re.fullmatch(
            r"max\(max_over_time\((\{[^}]*\}) \| logfmt \| unwrap (\w+) \[(\d+)([hms])\]\)\)",
            expr,
        )
        assert count or unwrap, f"leg {ref}: unsupported shape {expr!r}"
        m = count or unwrap
        selector = m.group(1)
        window = float(m.group(3)) * {"h": HOUR, "m": 60.0, "s": 1.0}[m.group(4)]
        in_window = [
            line for t, labels, line in rows
            if _matches(selector, labels) and NOW - window < t <= NOW
        ]
        if count:
            # Backtick (raw) or double-quoted literal; no escapes are used.
            filters = [
                (op, raw or quoted)
                for op, raw, quoted in re.findall(r'\|([=~]) (?:`([^`]*)`|"([^"]*)")', m.group(2))
            ]
            hits = [
                l for l in in_window
                if all((lit in l) if op == "=" else re.search(lit, l) is not None
                       for op, lit in filters)
            ]
            values[ref] = float(len(hits)) if hits else None
        else:
            field = m.group(2)
            nums = [
                float(v) for l in in_window
                for v in re.findall(rf"(?:^| ){field}=(-?\d+)(?: |$)", l)
            ]
            values[ref] = max(nums) if nums else None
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


def heartbeats(ages: list[int], first_ago_s: float = 60.0, spacing_s: float = 300.0) -> list[Row]:
    labels = {"job": "nas-archive", "archive": "spans", "host": "aduki-nas"}
    return [(NOW - first_ago_s - i * spacing_s, labels, _heartbeat(a)) for i, a in enumerate(ages)]


def resolver(lines: list[str], ago_s: float = 600.0) -> list[Row]:
    labels = {"job": "systemd-journal", "unit": RESOLVER_UNIT}
    return [(NOW - ago_s, labels, l) for l in lines]


class ArchiveFreshnessRuleEvaluation(unittest.TestCase):
    HEARTBEAT = "nas-span-export-heartbeat-absent-1h"
    STALE = "nas-span-archive-stale-36h"

    # spec: log-aggregation/exporter-hung
    def test_exporter_hung_fires_the_heartbeat_absent_rule(self) -> None:
        # Last heartbeat 61 min ago, older ones before it: none in the hour.
        hung = heartbeats([600] * 6, first_ago_s=HOUR + 60.0)
        self.assertTrue(evaluate_rule(ARCHIVE_RULE, self.HEARTBEAT, hung))
        # Nothing at all ever pushed (Loki NoData) fires too.
        self.assertTrue(evaluate_rule(ARCHIVE_RULE, self.HEARTBEAT, []))
        # Control: a heartbeat inside the hour keeps it normal.
        self.assertFalse(evaluate_rule(ARCHIVE_RULE, self.HEARTBEAT, heartbeats([600] * 6)))

    # spec: log-aggregation/exporter-alive-but-exporting-nothing
    def test_exporter_alive_but_exporting_nothing_fires_the_archive_stale_rule(self) -> None:
        stale_age = 36 * 3600 + 300  # newest exported span older than 36 h
        alive_but_stale = heartbeats([stale_age, stale_age - 300, stale_age - 600])
        self.assertTrue(evaluate_rule(ARCHIVE_RULE, self.STALE, alive_but_stale))
        # The heartbeats are arriving, so the hung rule stays quiet: this is
        # the stale rule's case, not the heartbeat rule's.
        self.assertFalse(evaluate_rule(ARCHIVE_RULE, self.HEARTBEAT, alive_but_stale))
        # Control: a recent newest-span age does not fire.
        self.assertFalse(evaluate_rule(ARCHIVE_RULE, self.STALE, heartbeats([600, 300, 900])))


class VpnGeoBlockImpactEvaluation(unittest.TestCase):
    IMPACT = "vpn-geo-blocked-impact-1h"

    # spec: log-aggregation/a-listener-hits-the-geo-block
    def test_a_listener_hitting_the_geo_block_fires_the_impact_rule(self) -> None:
        refused = _span("resolver.tier3", {"outcome": "skip", "skip_reason": "vpn_unavailable"})
        degraded_live = _span(
            "resolver.tier2",
            {"outcome": "win", "feed": "ww", "degraded": True, "feed_basis": "uk_play_failed"},
        )
        for line in (refused, degraded_live):
            with self.subTest(line=line):
                self.assertTrue(evaluate_rule(VPN_RULE, self.IMPACT, resolver([line])))
        # Control: a healthy UK live-radio span does not fire.
        healthy = _span("resolver.tier2", {"outcome": "win", "feed": "uk", "degraded": False})
        self.assertFalse(evaluate_rule(VPN_RULE, self.IMPACT, resolver([healthy])))
        summary = re.search(r"(?ms)summary: >-\n(.*?)\n\s*runbook:", _block(VPN_RULE, self.IMPACT))
        self.assertIn("A user just hit the geo-block", " ".join(summary.group(1).split()))


class RankFallbackConfirmationEvaluation(unittest.TestCase):
    # spec: log-aggregation/a-confirmation-on-a-healthy-ranker-does-not-disturb-the-ratio
    def test_phonetic_confirmation_counts_as_an_llm_success_like_auto_play(self) -> None:
        failures = [FAIL_NO_OPINION, FAIL_LOW_CONF, FAIL_INVALID, FAIL_INVALID]
        self.assertTrue(evaluate(RANK_FALLBACK_RULE, orch(failures)))
        # A phonetic-confirm success masks the failures exactly as an
        # auto-played llm_ranked success does.
        for success in (OK_RANKED_PHONETIC, OK_RANKED):
            with self.subTest(success=success):
                self.assertFalse(evaluate(RANK_FALLBACK_RULE, orch(failures + [success])))
        self.assertIn(f'confirm_trigger{ESC_EQ}"phonetic"', OK_RANKED_PHONETIC)
        self.assertIn('rank_path\x1b[2m=\x1b[0m"llm_ranked"', OK_RANKED_PHONETIC)
        # The rule never reads confirm_trigger: no query leg mentions it.
        exprs = [d["expr"] for d in _legs(_rule_blocks(RANK_FALLBACK_RULE)[0]).values() if "expr" in d]
        self.assertEqual(len(exprs), 2)
        for expr in exprs:
            self.assertNotIn("confirm_trigger", expr)


class RankingAlertSurvivesRedeploy(unittest.TestCase):
    # spec: log-aggregation/stack-redeploy-preserves-the-alert
    def test_rule_and_dashboard_panel_are_provisioned_from_the_deploy_tree(self) -> None:
        script = DEPLOY_SCRIPT.read_text()
        # The deploy rsyncs the whole loki-grafana tree, then restarts Grafana,
        # which reads provisioning at startup.
        self.assertIn('SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/loki-grafana" && pwd)"', script)
        self.assertRegex(script, r'(?m)^\s*rsync -avz .*"\$SRC_DIR/" ')
        self.assertIn("restart", script)
        for f in (RANK_FALLBACK_RULE, RANKING_DASHBOARD):
            self.assertTrue(f.is_relative_to(LOKI_GRAFANA), f)
            self.assertTrue(f.exists(), f)
        compose = (LOKI_GRAFANA / "compose.yml").read_text()
        self.assertIn("./grafana/provisioning:/etc/grafana/provisioning:ro", compose)
        self.assertIn("./grafana/dashboards:/var/lib/grafana/dashboards:ro", compose)
        provider = (LOKI_GRAFANA / "grafana/provisioning/dashboards/dashboards.yml").read_text()
        self.assertRegex(provider, r"(?m)^\s*path:\s*/var/lib/grafana/dashboards\s*$")
        datasource = (LOKI_GRAFANA / "grafana/provisioning/datasources/loki.yml").read_text()
        self.assertRegex(datasource, r"(?m)^\s*uid:\s*radiobox-loki\s*$")
        # Rule: unpaused and wired to the provisioned datasource, so it evaluates.
        rule = RANK_FALLBACK_RULE.read_text()
        self.assertRegex(rule, r"(?m)^\s*isPaused:\s*false\s*$")
        self.assertIn("datasourceUid: radiobox-loki", rule)
        # Dashboard: a rank_path breakdown panel on the same datasource.
        dash = json.loads(RANKING_DASHBOARD.read_text())
        breakdown = [
            p for p in dash["panels"]
            for t in p.get("targets", [])
            if "sum by (rank_path)" in t.get("expr", "")
            and t.get("datasource", {}).get("uid") == "radiobox-loki"
        ]
        self.assertTrue(breakdown, "no rank_path breakdown panel on radiobox-loki")


def readiness(connected: bool, country: str | None, ago_s: float, reason: str | None = None) -> Row:
    # resolver/src/vpn.ts startVpnReadinessLog(): pino writes compact JSON.
    line = json.dumps(
        {
            "level": 30,
            "time": 1,
            "msg": "vpn readiness",
            "connected": connected,
            "detected_country": country,
            "reason": reason,
        },
        separators=(",", ":"),
    )
    return (NOW - ago_s, {"job": "systemd-journal", "unit": RESOLVER_UNIT}, line)


def wakeword(ago_s: float, line: str = "wake_clips.uploaded clip=20261123T100000Z.wav") -> Row:
    # satellite/src/wake_clips.py: LOG.info("wake_clips.uploaded clip=%s", ...)
    return (NOW - ago_s, {"job": "systemd-journal", "unit": "radiobox-wakeword.service"}, line)


class VpnExitProactiveEvaluation(unittest.TestCase):
    PROACTIVE = "vpn-exit-not-uk-15m"

    # spec: log-aggregation/the-exit-is-blocked-overnight-with-no-listeners
    def test_blocked_exit_overnight_with_no_listeners_fires_with_not_uk_usable_summary(self) -> None:
        # Readiness lines only (no turn spans at all): every reading in the
        # 15 m window says not connected.
        overnight = [readiness(False, "GB", ago) for ago in (60, 120, 180, 240, 600)]
        self.assertTrue(evaluate_rule(VPN_RULE, self.PROACTIVE, overnight))
        tunnel_down = [readiness(False, None, 60, reason="check_failed")]
        self.assertTrue(evaluate_rule(VPN_RULE, self.PROACTIVE, tunnel_down))
        # A turn occurring alongside makes no difference.
        healthy_turn = _span("resolver.tier2", {"outcome": "win", "feed": "uk", "degraded": False})
        self.assertTrue(evaluate_rule(VPN_RULE, self.PROACTIVE, overnight + resolver([healthy_turn])))
        summary = re.search(r"(?ms)summary: >-\n(.*?)\n\s*runbook:", _block(VPN_RULE, self.PROACTIVE))
        self.assertIn("The exit is not UK-usable", " ".join(summary.group(1).split()))

    # spec: log-aggregation/the-exit-recovers
    def test_exit_recovering_returns_the_rule_to_normal_at_next_evaluation(self) -> None:
        blocked = [readiness(False, "GB", ago) for ago in (120, 180, 240, 600)]
        self.assertTrue(evaluate_rule(VPN_RULE, self.PROACTIVE, blocked))
        recovered = blocked + [readiness(True, "GB", 60)]
        self.assertFalse(evaluate_rule(VPN_RULE, self.PROACTIVE, recovered))


class RenamedFallbackLabelEvaluation(unittest.TestCase):
    # spec: log-aggregation/the-renamed-fallback-label-is-counted-exactly-as-its-predecessor-was
    def test_three_no_opinion_outcomes_fire_and_nothing_matches_only_the_retired_label(self) -> None:
        self.assertIn('"fallback_no_opinion"', FAIL_NO_OPINION)
        self.assertTrue(evaluate(RANK_FALLBACK_RULE, orch([FAIL_NO_OPINION] * 3)))
        # No provisioned query (alert leg or dashboard target) or fire-drill
        # fixture still names the retired label; each matches the new one.
        exprs = [
            d["expr"] for path in sorted(ALERTING_DIR.glob("*.yml"))
            for b in _rule_blocks(path) for d in _legs(b).values() if "expr" in d
        ]
        dash_dir = LOKI_GRAFANA / "grafana/dashboards"
        for path in sorted(dash_dir.glob("*.json")):
            for panel in json.loads(path.read_text())["panels"]:
                exprs += [t["expr"] for t in panel.get("targets", []) if "expr" in t]
        readme = (LOKI_GRAFANA / "README.md").read_text()
        drills = [l for l in readme.splitlines() if '"streams"' in l]
        self.assertTrue(drills, "no fire-drill fixture found in the README")
        for text in exprs + drills:
            self.assertNotIn("fallback_deterministic", text)
        rank_exprs = [e for e in exprs + drills if "fallback_" in e]
        self.assertTrue(rank_exprs)
        for text in rank_exprs:
            self.assertIn("fallback_no_opinion", text)


class WakeClipsFreshnessEvaluation(unittest.TestCase):
    RULE = "wake-clips-uploads-absent-48h"

    # spec: log-aggregation/wake-clips-stopped-arriving
    def test_no_clip_upload_for_48h_fires_the_wake_clips_rule(self) -> None:
        self.assertTrue(evaluate_rule(ARCHIVE_RULE, self.RULE, []))
        stale = [wakeword(48 * HOUR + 60), wakeword(60, "wake_clips.upload_failed clip=x.wav")]
        self.assertTrue(evaluate_rule(ARCHIVE_RULE, self.RULE, stale))
        # Control: one upload inside the 48 h keeps it normal.
        self.assertFalse(evaluate_rule(ARCHIVE_RULE, self.RULE, stale + [wakeword(47 * HOUR)]))


if __name__ == "__main__":
    unittest.main()
