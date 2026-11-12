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


WHATSAPP_RULE = ALERTING_DIR / "whatsapp-client-outdated.yml"
WHATSAPP_VERSION_SRC = REPO_ROOT / "deploy/whatsapp/patches/radiobox_version.go"
WHATSAPP_HOOKS_PATCH = REPO_ROOT / "deploy/whatsapp/patches/0001-radiobox-hooks.patch"
WHATSAPP_SELECTOR = '{job="systemd-journal", unit="radiobox-whatsapp.service"}'
# The bridge's own handler line: exactly one per events.ClientOutdated.
WHATSAPP_OUTDATED_LITERAL = "Client outdated - please update"
LAST_TS_PIPELINE = "| label_format ts=`{{ __timestamp__ | unixEpoch }}` | unwrap ts"

# Journal lines the unit writes, verbatim shapes (incident journal in the issue
# file + radiobox_version.go + the hooks patch + upstream main.go).
J_WHATSMEOW_405 = "Client outdated (405) connect failure (client version: 2.3000.1040847988)"
J_BRIDGE_405 = "❌ Client outdated - please update whatsmeow library"
J_REFRESHED = "radiobox whatsapp client_outdated refreshed=2.3000.1040847988→2.3000.1049558099"
J_FAILED = "radiobox whatsapp client_outdated refresh_failed reason=context deadline exceeded"
J_SKIPPED = "radiobox whatsapp client_outdated refresh_skipped reason=rate_limited"
J_UNCHANGED = "radiobox whatsapp client_outdated refresh_unchanged version=2.3000.1 latest=2.3000.1"
J_CONNECTED = "✓ Successfully connected to WhatsApp servers"
J_STARTUP_FAILED = "radiobox whatsapp startup refresh_failed reason=dial tcp: no route to host"
J_STARTUP_UNCHANGED = "radiobox whatsapp startup refresh_unchanged version=2.3000.1 latest=2.3000.1"


def _rule_data(path: Path) -> dict[str, dict[str, str]]:
    """refId -> {datasourceUid, expr, type, expression} from the rule's data list."""
    lines = path.read_text().splitlines()
    out: dict[str, dict[str, str]] = {}
    current: dict[str, str] | None = None
    i = 0
    while i < len(lines):
        line = lines[i]
        m = re.match(r"^\s+- refId: (\w+)$", line)
        if m:
            current = {}
            out[m.group(1)] = current
        elif current is not None:
            st = line.strip()
            for key in ("datasourceUid", "type", "expression"):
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
        i += 1
    return out


def _evaluate_whatsapp_rule(journal: list[tuple[float, str]]) -> bool:
    """Evaluate the provisioned rule against one 24 h journal, as Loki+Grafana would.

    Supports exactly the two leg shapes the rule may use; anything else fails
    loudly instead of being silently approximated:
      sum(count_over_time(SEL |= `lit` [24h]))                -> match count
      max(max_over_time(SEL |= `lit` <LAST_TS_PIPELINE> [24h])) -> last match, unix s
    NoData (no match) becomes 0, as the replaceNN reduce does.
    """
    data = _rule_data(WHATSAPP_RULE)
    values: dict[str, float] = {}
    for ref, d in data.items():
        if d.get("datasourceUid") != "radiobox-loki":
            continue
        expr = d["expr"]
        lits = re.findall(r"\|= `([^`]*)`", expr)
        assert len(lits) == 1, f"leg {ref}: expected one line filter, got {lits}"
        assert WHATSAPP_SELECTOR in expr, f"leg {ref}: wrong selector"
        hits = [t for t, line in journal if lits[0] in line]
        if expr.startswith("sum(count_over_time(") and LAST_TS_PIPELINE not in expr:
            values[ref] = float(len(hits))
        elif expr.startswith("max(max_over_time(") and LAST_TS_PIPELINE in expr:
            values[ref] = float(int(max(hits))) if hits else 0.0
        else:
            raise AssertionError(f"leg {ref}: unsupported shape {expr!r}")
    for ref, d in data.items():
        if d.get("type") == "reduce":
            values[ref] = values.get(d["expression"], 0.0)
    cond = data["C"]["expression"]
    py = re.sub(r"\$(\w+)", lambda m: repr(values[m.group(1)]), cond)
    py = py.replace("||", " or ").replace("&&", " and ")
    return bool(eval(py, {"__builtins__": {}}, {}))


T0 = 1_794_490_000.0  # an arbitrary epoch second


class WhatsappClientOutdatedRule(unittest.TestCase):
    """`.scratch/whatsapp-bridge-stability/06-client-outdated-405-silent-death.md` unit 3"""

    def test_rule_file_exists(self) -> None:
        self.assertTrue(WHATSAPP_RULE.exists(), f"missing {WHATSAPP_RULE}")

    def test_matched_literals_are_what_the_bridge_logs(self) -> None:
        src = WHATSAPP_VERSION_SRC.read_text()
        self.assertIn('"radiobox whatsapp %s refresh_failed reason=', src)
        self.assertIn('"radiobox whatsapp %s refreshed=%s', src)
        self.assertIn('"client_outdated"', src)
        hooks = WHATSAPP_HOOKS_PATCH.read_text()
        # Exactly one handler line per ClientOutdated event, right next to the refresh.
        self.assertEqual(hooks.count(WHATSAPP_OUTDATED_LITERAL), 1)
        self.assertIn(J_BRIDGE_405.split("❌ ")[1], hooks)

    def test_legs_on_the_whatsapp_unit(self) -> None:
        q = logql_of(WHATSAPP_RULE)
        self.assertEqual(q.count(WHATSAPP_SELECTOR), 3)
        self.assertIn(f"|= `{WHATSAPP_OUTDATED_LITERAL}`", q)
        self.assertIn("|= `client_outdated refresh_failed`", q)
        self.assertIn("|= `client_outdated refreshed=`", q)
        self.assertEqual(q.count("[24h]"), 3)

    def test_does_not_match_the_bare_client_outdated_substring(self) -> None:
        # whatsmeow's own "Client outdated (405) connect failure" line shares the
        # unit; the bare substring would count every 405 twice.
        self.assertNotIn("|= `Client outdated`", logql_of(WHATSAPP_RULE))

    def test_window_and_nodata_reduce(self) -> None:
        text = WHATSAPP_RULE.read_text()
        froms = re.findall(r"(?m)^\s+from: (\d+)$", text)
        self.assertTrue(froms)
        self.assertEqual(set(froms), {"86400"})
        self.assertEqual(text.count("mode: replaceNN"), 3)
        self.assertIn("noDataState: OK", text)

    def test_labels_and_runbook(self) -> None:
        text = WHATSAPP_RULE.read_text()
        self.assertRegex(text, r"(?m)^\s+surface: whatsapp$")
        self.assertRegex(text, r"(?m)^\s+runbook:")
        self.assertRegex(text, r"(?m)^\s+- uid: whatsapp-client-outdated-24h$")

    # --- realistic per-episode journals --------------------------------------

    def test_quiet_when_nothing_happened(self) -> None:
        self.assertFalse(_evaluate_whatsapp_rule([]))

    def test_quiet_on_routine_startup_refresh_lines(self) -> None:
        # Boot with no network yet: the startup refresh fails open, bridge connects.
        self.assertFalse(_evaluate_whatsapp_rule([
            (T0, J_STARTUP_FAILED), (T0 + 1, J_CONNECTED),
            (T0 + 600, J_STARTUP_UNCHANGED), (T0 + 601, J_CONNECTED),
        ]))

    def test_quiet_after_a_healed_episode_including_the_whatsmeow_line(self) -> None:
        self.assertFalse(_evaluate_whatsapp_rule([
            (T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405),
            (T0 + 0.05, J_REFRESHED), (T0 + 5.1, J_CONNECTED),
        ]))

    def test_quiet_when_a_second_405_lands_while_the_refresh_is_fetching(self) -> None:
        # Two reconnect sources raced in the incident (lla 00:24:45, atn 00:24:51);
        # a second event during the fetch is rate-limited, then the refresh lands.
        self.assertFalse(_evaluate_whatsapp_rule([
            (T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405),
            (T0 + 1.2, J_WHATSMEOW_405), (T0 + 1.2, J_BRIDGE_405), (T0 + 1.2, J_SKIPPED),
            (T0 + 2.5, J_REFRESHED), (T0 + 8, J_CONNECTED),
        ]))

    def test_fires_on_a_405_with_no_refresh_at_all(self) -> None:
        self.assertTrue(_evaluate_whatsapp_rule([(T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405)]))

    def test_fires_on_a_failed_refresh(self) -> None:
        self.assertTrue(_evaluate_whatsapp_rule([
            (T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405), (T0 + 5, J_FAILED),
        ]))

    def test_fires_on_any_failed_refresh_even_without_the_405_line(self) -> None:
        # Recorded decision: any refresh_failed line fires on its own (e.g. the
        # handler line was lost to journald rate limiting or a shipping gap).
        self.assertTrue(_evaluate_whatsapp_rule([
            (T0, J_BRIDGE_405), (T0 + 0.05, J_REFRESHED), (T0 + 3600, J_FAILED),
        ]))

    def test_fires_when_no_newer_version_exists(self) -> None:
        self.assertTrue(_evaluate_whatsapp_rule([
            (T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405), (T0 + 0.1, J_UNCHANGED),
        ]))

    def test_fires_when_the_refreshed_version_is_rejected_too(self) -> None:
        # Reconnect with the new version gets a 405 again; its refresh is
        # rate-limited and the bridge stays dead.
        self.assertTrue(_evaluate_whatsapp_rule([
            (T0, J_WHATSMEOW_405), (T0, J_BRIDGE_405), (T0 + 0.05, J_REFRESHED),
            (T0 + 5.2, J_WHATSMEOW_405), (T0 + 5.2, J_BRIDGE_405), (T0 + 5.2, J_SKIPPED),
        ]))

    def test_fires_on_a_later_405_after_an_earlier_healed_one(self) -> None:
        self.assertTrue(_evaluate_whatsapp_rule([
            (T0, J_BRIDGE_405), (T0 + 0.05, J_REFRESHED), (T0 + 6, J_CONNECTED),
            (T0 + 7200, J_WHATSMEOW_405), (T0 + 7200, J_BRIDGE_405), (T0 + 7200.1, J_UNCHANGED),
        ]))
