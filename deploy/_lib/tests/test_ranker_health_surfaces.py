"""Run from repo root: python3 -m unittest deploy._lib.tests.test_ranker_health_surfaces

inference-liveness-probes/02: the orchestrator `/health` payload carries a
`ranker` block (`status` = unknown|ok|degraded, `last_probe_at`, and `reason`
only when degraded) from the synthetic on-demand-ranker probe. Neither
`health-check.sh` nor the post-deploy verification role read it, so a deploy
that leaves the ranker unreachable (wrong Ollama URL, model not pulled) passes
verification silently.

Two surfaces, two kinds of coverage:

- `deploy/satellite/health-check.sh` — behavioural. The script is sourceable
  (`BASH_SOURCE[0]` guard at the bottom), so each case below sources it with
  `systemctl_is_active` and `run_remote_root` stubbed to return a canned
  `/health` body, runs `check_orchestrator`, and reads the resulting
  ORCHESTRATOR_* variables. A degraded ranker must WARN (status `degraded`,
  exit 1) and never `failed` (exit 2): the spec says "A degraded ranker MUST
  NOT fail the orchestrator health response"
  (openspec/specs/content-resolution/spec.md).

- `deploy/ansible/roles/verification/tasks/main.yml` — textual. The wait+assert
  pair cannot be executed offline, so the tests pin the load-bearing strings:
  an `until` that waits for the status to leave `unknown`, an assert on `ok`,
  and a retries expression derived from
  `radiobox_ranker_probe_initial_delay_secs` (so raising the configured initial
  delay lengthens the wait instead of flaking the deploy).
"""

from __future__ import annotations

import json
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
HEALTH_CHECK = REPO_ROOT / "deploy/satellite/health-check.sh"
VERIFICATION_TASKS = REPO_ROOT / "deploy/ansible/roles/verification/tasks/main.yml"


def run_check_orchestrator(health_json: str, unit_state: str = "active") -> dict:
    """Source health-check.sh, stub the remote, run check_orchestrator.

    Returns the ORCHESTRATOR_STATUS / MESSAGE / DETAIL the function set.
    """
    script = f"""
set -uo pipefail
source {HEALTH_CHECK!s}

systemctl_is_active() {{ echo {unit_state!r}; }}
run_remote_root() {{ cat <<'HEALTHJSON'
{health_json}
HEALTHJSON
}}

check_orchestrator
printf 'STATUS=%s\\n' "$ORCHESTRATOR_STATUS"
printf 'MESSAGE=%s\\n' "$ORCHESTRATOR_MESSAGE"
printf 'DETAIL=%s\\n' "$ORCHESTRATOR_DETAIL"
"""
    proc = subprocess.run(
        ["bash", "-c", script],
        capture_output=True,
        text=True,
        cwd=str(REPO_ROOT),
        timeout=60,
    )
    out = {}
    for line in proc.stdout.splitlines():
        if line.startswith(("STATUS=", "MESSAGE=", "DETAIL=")):
            key, _, value = line.partition("=")
            out[key.lower()] = value
    if not out:
        raise AssertionError(
            f"check_orchestrator produced no variables\n"
            f"rc={proc.returncode}\nstdout={proc.stdout}\nstderr={proc.stderr}"
        )
    return out


def health_body(ranker: dict | None) -> str:
    body = {
        "orchestrator": {"running": True},
        "resolver": {"reachable": True},
    }
    if ranker is not None:
        body["ranker"] = ranker
    return json.dumps(body)


class TestHealthCheckReadsRankerBlock(unittest.TestCase):
    def test_degraded_ranker_warns_but_does_not_fail(self):
        """status=degraded -> checker WARNs (degraded, exit 1), never failed."""
        result = run_check_orchestrator(
            health_body(
                {
                    "status": "degraded",
                    "last_probe_at": "2026-09-20T10:00:00Z",
                    "reason": "ollama unreachable",
                }
            )
        )
        self.assertEqual(result["status"], "degraded", result)
        self.assertNotEqual(result["status"], "failed", result)
        self.assertIn("ranker", result["message"].lower(), result)
        self.assertIn("ollama unreachable", result["message"], result)
        self.assertIn('"ranker_status":"degraded"', result["detail"], result)

    def test_ok_ranker_is_healthy_and_reported_in_detail(self):
        result = run_check_orchestrator(
            health_body({"status": "ok", "last_probe_at": "2026-09-20T10:00:00Z"})
        )
        self.assertEqual(result["status"], "healthy", result)
        self.assertIn('"ranker_status":"ok"', result["detail"], result)
        self.assertIn("2026-09-20T10:00:00Z", result["detail"], result)
        # Human mode prints only the message, so the passing case must name
        # the probe and its timestamp there too (critic finding 2026-09-20).
        self.assertIn("ranker ok, probed 2026-09-20T10:00:00Z", result["message"], result)

    def test_unknown_ranker_is_healthy_and_says_the_probe_has_not_run(self):
        result = run_check_orchestrator(
            health_body({"status": "unknown", "last_probe_at": None})
        )
        self.assertEqual(result["status"], "healthy", result)
        self.assertIn('"ranker_status":"unknown"', result["detail"], result)
        self.assertIn("not yet run", result["message"], result)

    def test_missing_ranker_block_does_not_fail_the_check(self):
        """An older orchestrator binary has no `ranker` key at all."""
        result = run_check_orchestrator(health_body(None))
        self.assertEqual(result["status"], "healthy", result)
        self.assertIn('"ranker_status":"unknown"', result["detail"], result)

    def test_detail_stays_valid_json(self):
        result = run_check_orchestrator(
            health_body({"status": "ok", "last_probe_at": "2026-09-20T10:00:00Z"})
        )
        parsed = json.loads(result["detail"])
        self.assertTrue(parsed["resolver_reachable"])
        self.assertEqual(parsed["ranker_status"], "ok")
        self.assertEqual(parsed["ranker_last_probe_at"], "2026-09-20T10:00:00Z")

    def test_null_last_probe_at_serialises_as_json_null(self):
        result = run_check_orchestrator(
            health_body({"status": "unknown", "last_probe_at": None})
        )
        self.assertIsNone(json.loads(result["detail"])["ranker_last_probe_at"])


class TestVerificationWaitsForTheRankerProbe(unittest.TestCase):
    def setUp(self):
        self.tasks = VERIFICATION_TASKS.read_text()

    def test_verification_waits_for_the_probe_to_leave_unknown(self):
        self.assertIn("ranker.status", self.tasks)
        until_lines = [
            line
            for line in self.tasks.splitlines()
            if "until:" in line and "ranker" in line
        ]
        self.assertTrue(
            until_lines, "expected an `until:` that polls the ranker block"
        )
        self.assertTrue(
            any("unknown" in line for line in until_lines),
            f"the ranker `until:` must wait for the status to leave 'unknown': {until_lines}",
        )

    def test_verification_asserts_the_ranker_is_ok(self):
        self.assertRegex(
            self.tasks,
            r"ranker\.status\s*==\s*'ok'",
            "verification must assert the ranker probe reported ok",
        )

    def test_wait_length_follows_the_configured_initial_delay(self):
        retries_lines = [
            line
            for line in self.tasks.splitlines()
            if "retries:" in line and "radiobox_ranker_probe_initial_delay_secs" in line
        ]
        self.assertTrue(
            retries_lines,
            "the ranker wait's retries must derive from "
            "radiobox_ranker_probe_initial_delay_secs so a longer configured "
            "initial delay lengthens the wait",
        )


if __name__ == "__main__":
    unittest.main()
