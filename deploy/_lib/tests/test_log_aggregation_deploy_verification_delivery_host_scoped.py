# spec: log-aggregation/deploy-verification-confirms-end-to-end-delivery
"""Run from repo root: python3 -m unittest deploy._lib.tests.test_log_aggregation_deploy_verification_delivery_host_scoped

Deploy verification must confirm that a recent log line *from the source host*
is queryable in Loki. Alloy promotes the journal's `_HOSTNAME` to the `host`
label, so the delivery query must match `host` on the target's journal
hostname (the `ansible_nodename` fact), not the inventory name. Parsed from the
task's `cmd` (comments ignored); nothing contacts Loki.
"""

from __future__ import annotations

import re
import unittest

from deploy._lib.tests.test_network_isolation_verify_script_checks_source_and_generated_unit_presence import (
    find_task,
    key_value,
)


def delivery_query() -> str:
    _, lines = find_task("recent log line from this host is queryable in Loki")
    cmd = key_value(lines, "cmd")
    assert cmd, "delivery task has no cmd"
    m = re.search(r"--data-urlencode '(query=\{[^']*\})'", cmd)
    assert m, f"no query= argument in cmd: {cmd!r}"
    return m.group(1)


class DeliveryQueryScopedToSourceHost(unittest.TestCase):
    def test_query_matches_orchestrator_unit_on_this_hosts_journal_hostname(self):
        matchers = dict(
            re.findall(r'(\w+)="([^"]*)"', delivery_query())
        )
        self.assertEqual(matchers.get("unit"), "radiobox-orchestrator.service")
        self.assertEqual(matchers.get("host"), "{{ ansible_nodename }}")


if __name__ == "__main__":
    unittest.main()
