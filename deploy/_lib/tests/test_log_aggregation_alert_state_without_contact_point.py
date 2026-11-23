"""Run from repo root: python3 -m unittest deploy._lib.tests.test_log_aggregation_alert_state_without_contact_point

The ranker-probe and both VPN alert rules must surface as Grafana alert state
whether or not a contact point exists: each rule file is provisioned on its
own (unpaused, Grafana-managed, no contact point or policy of its own, no
per-rule receiver wiring), so taking the ntfy contact-point file away leaves
the rules loaded and firing in Grafana, and adding a notifier later reaches
them through the default policy with no rule edit.

Textual parse like the sibling deploy/_lib tests (pyyaml is unavailable).
"""

from __future__ import annotations

import re
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[3]
ALERTING_DIR = REPO_ROOT / "deploy/nas/loki-grafana/grafana/provisioning/alerting"
CONTACT_POINT_FILE = ALERTING_DIR / "contact-point-ntfy.yml"
RANKER_PROBE = ALERTING_DIR / "ranker-probe-degraded.yml"
VPN = ALERTING_DIR / "vpn-geo-blocked.yml"

# Keys that wire a rule (or a file) to a notification channel.
NOTIFIER_KEYS = (
    "contactPoints",
    "policies",
    "notification_settings",
    "receiver",
    "receivers",
)


def code_lines(path: Path) -> list[str]:
    """Lines with full-line and trailing ` #` comments removed."""
    out: list[str] = []
    for line in path.read_text().splitlines():
        if line.lstrip().startswith("#"):
            continue
        out.append(re.sub(r"\s+#.*$", "", line))
    return out


def rules(path: Path) -> list[list[str]]:
    """Each `- uid:` rule item of a provisioning file, as its lines."""
    lines = code_lines(path)
    result: list[list[str]] = []
    for i, line in enumerate(lines):
        m = re.match(r"^(\s*)- uid:", line)
        if not m:
            continue
        indent = len(m.group(1))
        body = [line]
        for cont in lines[i + 1:]:
            if cont.strip() and len(cont) - len(cont.lstrip(" ")) <= indent:
                break
            body.append(cont)
        result.append(body)
    return result


def field(rule: list[str], key: str) -> str | None:
    for line in rule:
        m = re.match(rf"^\s*(?:- )?{key}:\s*(.*)$", line)
        if m:
            return m.group(1).strip()
    return None


def contact_point_names() -> list[str]:
    return re.findall(r"^\s*(?:- )?name:\s*(\S+)", "\n".join(
        l for l in code_lines(CONTACT_POINT_FILE)
    ), flags=re.M)


class AlertStateWithoutContactPoint(unittest.TestCase):
    def assert_alert_state_without_notifier(self, path: Path, uids: list[str]) -> None:
        text = "\n".join(code_lines(path))
        # Provisioned as Grafana-managed rules in their own file.
        self.assertRegex(text, r"(?m)^apiVersion: 1$")
        self.assertRegex(text, r"(?m)^groups:$")
        self.assertRegex(text, r"(?m)^\s+folder: Radiobox$")

        # No contact point configured: the rule file carries no notifier of
        # its own and names none, so it loads with the contact-point file gone.
        for key in NOTIFIER_KEYS:
            self.assertNotRegex(
                text, rf"(?m)^\s*(?:- )?{key}:",
                f"{path.name} wires {key}: delivery would depend on a notifier",
            )
        for name in contact_point_names():
            self.assertNotIn(name, text, f"{path.name} names contact point {name}")

        by_uid = {field(r, "uid"): r for r in rules(path)}
        self.assertEqual(sorted(by_uid), sorted(uids))
        for uid in uids:
            rule = by_uid[uid]
            # Firing state is visible in Grafana: the rule is evaluated.
            self.assertEqual(field(rule, "isPaused"), "false", uid)
            self.assertTrue(field(rule, "title"), uid)
            self.assertTrue(field(rule, "condition"), uid)
            # Inherits the default policy: no per-rule routing.
            self.assertIsNone(field(rule, "notification_settings"), uid)
            self.assertIsNone(field(rule, "receiver"), uid)

    def assert_default_policy_catches_every_rule(self) -> None:
        """A notifier added later reaches unrouted rules via the default policy."""
        text = "\n".join(code_lines(CONTACT_POINT_FILE))
        self.assertRegex(text, r"(?m)^policies:$")
        policy = text.split("policies:", 1)[1]
        self.assertRegex(policy, r"(?m)^\s*(?:- )?receiver:\s*\S+")
        # A matcher on the root policy would stop it catching every rule.
        for key in ("matchers", "object_matchers", "routes"):
            self.assertNotRegex(policy, rf"(?m)^\s*(?:- )?{key}:", key)

    # spec: log-aggregation/delivery-is-alert-state-until-a-contact-point-exists
    def test_ranker_probe_alert_is_alert_state_until_a_contact_point_exists(self) -> None:
        self.assert_alert_state_without_notifier(RANKER_PROBE, ["ranker-probe-degraded-30m"])
        self.assert_default_policy_catches_every_rule()

    # spec: log-aggregation/vpn-alert-delivery-is-alert-state-until-a-contact-point-exists
    def test_vpn_alerts_are_alert_state_until_a_contact_point_exists(self) -> None:
        self.assert_alert_state_without_notifier(
            VPN, ["vpn-geo-blocked-impact-1h", "vpn-exit-not-uk-15m"]
        )
        self.assert_default_policy_catches_every_rule()


if __name__ == "__main__":
    unittest.main()
