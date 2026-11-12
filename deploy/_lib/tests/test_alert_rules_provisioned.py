"""Run from repo root: python3 -m unittest deploy._lib.tests.test_alert_rules_provisioned

Guards the provisioned Grafana alert rules under
`deploy/nas/loki-grafana/grafana/provisioning/alerting/`.

Two alive-but-dead gaps motivated the newest two files:

- `.scratch/inference-liveness-probes/01-grafana-alert-on-degraded-ranker-probe.md`
  — `/health.ranker` flips to degraded within 15 min of Ollama going wrong and
  nothing watches it.
- `.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md` — a BBC-blocked
  VPN exit left the box green from every angle for 7.5 hours.

Grafana loads these files at startup; a malformed or duplicate-uid file is
dropped SILENTLY, which reads exactly like a healthy system. pyyaml is not
available in this repo's python (checked: `import yaml` fails), and the other
`deploy/_lib` tests are deliberately dependency-free textual parses, so this
guard is textual too: it asserts the provisioning contract Grafana needs
(apiVersion, folder, datasource uid, globally unique rule uids) plus the LogQL
fragments each new rule exists to match.
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ALERTING_DIR = REPO_ROOT / "deploy/nas/loki-grafana/grafana/provisioning/alerting"

RANKER_RULE = ALERTING_DIR / "ranker-probe-degraded.yml"
VPN_RULE = ALERTING_DIR / "vpn-geo-blocked.yml"


def rule_files() -> list[Path]:
    # Rule files only: contact-point/policy provisioning (contact-point-ntfy.yml)
    # shares the directory but declares no `groups:`.
    return sorted(
        p for p in ALERTING_DIR.glob("*.yml")
        if re.search(r"(?m)^groups:", p.read_text())
    )


def logql_of(path: Path) -> str:
    """The LogQL bodies only — the `expr: >-` folded blocks, no comments.

    Comments are where the traps get *explained* (e.g. "do not match
    `reason=`"), so assertions about what the query must NOT contain have to
    read past them or they assert the opposite of what they claim.
    """
    out: list[str] = []
    lines = path.read_text().splitlines()
    for i, line in enumerate(lines):
        stripped = line.strip()
        if not stripped.startswith("expr:"):
            continue
        indent = len(line) - len(line.lstrip())
        for cont in lines[i + 1:]:
            if not cont.strip():
                break
            if len(cont) - len(cont.lstrip()) <= indent:
                break
            out.append(cont.strip())
    return "\n".join(out)


class AlertRuleProvisioningContract(unittest.TestCase):
    def test_every_rule_file_declares_apiversion_1(self) -> None:
        for path in rule_files():
            with self.subTest(rule=path.name):
                self.assertRegex(
                    path.read_text(),
                    r"(?m)^apiVersion: 1$",
                    f"{path.name} has no `apiVersion: 1` — Grafana ignores the file",
                )

    def test_every_group_is_in_the_radiobox_folder(self) -> None:
        for path in rule_files():
            with self.subTest(rule=path.name):
                self.assertRegex(
                    path.read_text(),
                    r"(?m)^\s+folder: Radiobox$",
                    f"{path.name} does not provision into the Radiobox folder",
                )

    def test_rule_uids_are_unique_across_all_files(self) -> None:
        seen: dict[str, str] = {}
        for path in rule_files():
            for uid in re.findall(r"(?m)^\s*-?\s*uid:\s*(\S+)\s*$", path.read_text()):
                self.assertNotIn(
                    uid,
                    seen,
                    f"uid {uid!r} is used by both {seen.get(uid)} and {path.name}; "
                    "Grafana keeps one rule and silently drops the other",
                )
                seen[uid] = path.name
        self.assertTrue(seen, "no rule uids found at all")

    def test_loki_queries_name_the_provisioned_datasource_uid(self) -> None:
        # Anything that is not the `__expr__` server-side expression datasource
        # must be the Loki datasource provisioned by datasources/loki.yml.
        for path in rule_files():
            for uid in re.findall(r"(?m)^\s*datasourceUid:\s*(\S+)\s*$", path.read_text()):
                with self.subTest(rule=path.name, datasourceUid=uid):
                    self.assertIn(uid, {"__expr__", "radiobox-loki"})

    def test_no_rule_is_provisioned_paused(self) -> None:
        for path in rule_files():
            with self.subTest(rule=path.name):
                self.assertNotRegex(path.read_text(), r"(?m)^\s*isPaused:\s*true\s*$")


class RankerProbeDegradedRule(unittest.TestCase):
    """`.scratch/inference-liveness-probes/01-...md`"""

    def test_rule_file_exists(self) -> None:
        self.assertTrue(RANKER_RULE.exists(), f"missing {RANKER_RULE}")

    def test_matches_the_degraded_probe_line_the_orchestrator_emits(self) -> None:
        text = logql_of(RANKER_RULE)
        # crates/radiobox-orchestrator/src/ranker_probe.rs: the warn! message is
        # `ranker liveness probe DEGRADED — ...`. Orchestrator tracing output is
        # ANSI-coloured, so only the message text is a contiguous match.
        self.assertIn("ranker liveness probe DEGRADED", text)
        self.assertIn('{unit="radiobox-orchestrator.service"}', text)

    def test_matches_both_probe_outcomes_so_the_alert_clears_on_recovery(self) -> None:
        # The rule is `>= 1 degraded AND 0 ok` over one window (same shape as
        # rank-fallback.yml). Without the healthy-probe leg it can only clear
        # when the degraded lines age out, which is how it shipped first. Both
        # literals come from crates/radiobox-orchestrator/src/ranker_probe.rs
        # and are pinned there by tests/ranker_liveness_probe.rs.
        text = logql_of(RANKER_RULE)
        self.assertIn("ranker liveness probe DEGRADED", text)
        self.assertIn("ranker liveness probe ok", text)
        self.assertRegex(
            RANKER_RULE.read_text(),
            r"\$FA\s*>=\s*1\)?\s*&&\s*\(?\$FB\s*==\s*0",
            "the firing condition must require zero healthy probes, else the "
            "alert clears a full window after recovery instead of at the "
            "first good probe",
        )

    def test_does_not_match_on_a_keyvalue_pair(self) -> None:
        # ANSI escapes sit around the `=` in the orchestrator's output, so a
        # `field=value` matcher never fires. Same note as rank-fallback.yml.
        # Only the LogQL is under test — the header comment names `reason=`
        # precisely to explain why the query must not use it.
        self.assertNotIn("reason=", logql_of(RANKER_RULE))


class VpnGeoBlockedRule(unittest.TestCase):
    """`.scratch/bbc-vpn-uk-exit-blocked/02-vpn-block-invisible.md`"""

    def test_rule_file_exists(self) -> None:
        self.assertTrue(VPN_RULE.exists(), f"missing {VPN_RULE}")

    def test_impact_rule_matches_the_resolver_skip_spans(self) -> None:
        text = logql_of(VPN_RULE)
        self.assertIn("vpn_unavailable", text)
        self.assertIn('{unit="radiobox-resolver.service"}', text)
        self.assertIn("resolver.tier", text)

    def test_proactive_rule_matches_the_periodic_readiness_line(self) -> None:
        text = logql_of(VPN_RULE)
        self.assertIn("vpn readiness", text)
        self.assertIn('"connected":false', text)
        self.assertIn('"connected":true', text)

    def test_file_provisions_both_an_impact_and_a_proactive_rule(self) -> None:
        uids = re.findall(r"(?m)^\s*-\s*uid:\s*(\S+)\s*$", VPN_RULE.read_text())
        self.assertEqual(
            len(uids),
            2,
            f"expected an impact rule and a proactive rule, found uids={uids}",
        )


if __name__ == "__main__":
    unittest.main()


ARCHIVE_RULE = ALERTING_DIR / "nas-archive-freshness.yml"
EXPORT_SCRIPT = REPO_ROOT / "deploy/nas/loki-grafana/span-export/export-spans.sh"
WAKE_CLIPS_SRC = REPO_ROOT / "satellite/src/wake_clips.py"


class NasArchiveFreshnessRules(unittest.TestCase):
    """`.scratch/nas-archive-freshness-alert/01-archive-freshness-alert.md`"""

    def _rule_block(self, uid: str) -> str:
        text = ARCHIVE_RULE.read_text()
        m = re.search(rf"(?ms)^\s*-\s*uid:\s*{re.escape(uid)}\s*$(.*?)(?=^\s*-\s*uid:|\Z)", text)
        self.assertIsNotNone(m, f"no rule uid {uid}")
        return m.group(1)

    def test_rule_file_exists(self) -> None:
        self.assertTrue(ARCHIVE_RULE.exists(), f"missing {ARCHIVE_RULE}")

    def test_provisions_exactly_the_three_rules(self) -> None:
        uids = re.findall(r"(?m)^\s*-\s*uid:\s*(\S+)\s*$", ARCHIVE_RULE.read_text())
        self.assertEqual(
            uids,
            [
                "nas-span-export-heartbeat-absent-1h",
                "nas-span-archive-stale-36h",
                "wake-clips-uploads-absent-48h",
            ],
        )

    def test_group_and_labels(self) -> None:
        text = ARCHIVE_RULE.read_text()
        self.assertRegex(text, r"(?m)^\s+name: radiobox-nas-archives$")
        self.assertRegex(text, r"(?m)^\s+interval: 5m$")
        self.assertEqual(len(re.findall(r"(?m)^\s+surface: nas-archive$", text)), 3)
        self.assertEqual(len(re.findall(r"(?m)^\s+runbook:", text)), 3)

    def test_heartbeat_rule_selects_what_the_exporter_pushes(self) -> None:
        block = self._rule_block("nas-span-export-heartbeat-absent-1h")
        self.assertIn('{job="nas-archive", archive="spans"}[1h]', block)
        self.assertIn("count_over_time", block)
        self.assertIn("mode: replaceNN", block)
        self.assertRegex(block, r"expression: \$FA == 0")
        script = EXPORT_SCRIPT.read_text()
        self.assertIn('"job":"nas-archive"', script)
        self.assertIn('"archive":"spans"', script)

    def test_stale_rule_unwraps_the_heartbeat_age_field(self) -> None:
        block = self._rule_block("nas-span-archive-stale-36h")
        self.assertIn("| logfmt", block)
        self.assertIn("unwrap newest_span_age_s", block)
        self.assertRegex(block, r"> 129600")
        self.assertIn("noDataState: OK", block)
        self.assertIn("newest_span_age_s=", EXPORT_SCRIPT.read_text())

    def test_wake_clips_rule_matches_the_pi_upload_line(self) -> None:
        # D1: the Pi's own log line, emitted only after a 2xx upload.
        self.assertIn('"wake_clips.uploaded clip=', WAKE_CLIPS_SRC.read_text())
        block = self._rule_block("wake-clips-uploads-absent-48h")
        self.assertIn(
            '{job="systemd-journal", unit="radiobox-wakeword.service"} |= "wake_clips.uploaded"',
            block,
        )
        self.assertIn("[48h]", block)
        self.assertIn("from: 172800", block)
        self.assertIn("mode: replaceNN", block)
        self.assertRegex(block, r"expression: \$FA == 0")
