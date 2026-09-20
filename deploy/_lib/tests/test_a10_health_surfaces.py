"""health-check.sh surfaces the orchestrator's `a10` reachability block.

`.scratch/a10-eq-rearm-after-power-cycle` (decision 2026-09-20): the A10 going
off the network was invisible for weeks. It is now on `/health`, and the Pi
health check prints it — but the A10 is a best-effort *cosmetic* device, so an
unreachable speaker annotates the message and NEVER changes the status.
"""

import json
import subprocess
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
HEALTH_CHECK = REPO_ROOT / "deploy/satellite/health-check.sh"


def run_check_orchestrator(health_json: str) -> dict:
    """Source health-check.sh, stub the remote, run check_orchestrator.

    Same harness as `test_ranker_health_surfaces.py` (inlined: the suite is
    run via `unittest discover -t .` from the repo root, so sibling test
    modules are not importable).
    """
    script = f"""
set -uo pipefail
source {HEALTH_CHECK!s}

systemctl_is_active() {{ echo 'active'; }}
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


def health_body(a10: dict | None) -> str:
    body = {
        "orchestrator": {"running": True},
        "resolver": {"reachable": True},
        "ranker": {"status": "ok", "last_probe_at": "2026-09-20T09:00:00Z"},
    }
    if a10 is not None:
        body["a10"] = a10
    return json.dumps(body)


class TestHealthCheckReadsA10Block(unittest.TestCase):
    def test_unreachable_a10_annotates_but_does_not_change_status(self):
        result = run_check_orchestrator(
            health_body(
                {
                    "reachable": False,
                    "consecutive_failures": 3,
                    "last_ok_at": None,
                    "last_error": "audio-pro:80 unreachable on https and http",
                }
            )
        )
        self.assertEqual(result["status"], "healthy")
        self.assertIn("A10 unreachable: audio-pro:80 unreachable", result["message"])
        self.assertIs(json.loads(result["detail"])["a10_reachable"], False)

    def test_reachable_a10_is_quiet(self):
        result = run_check_orchestrator(
            health_body(
                {
                    "reachable": True,
                    "consecutive_failures": 0,
                    "last_ok_at": "2026-09-20T09:00:00Z",
                    "last_error": None,
                }
            )
        )
        self.assertEqual(result["status"], "healthy")
        self.assertNotIn("A10 unreachable", result["message"])
        self.assertIs(json.loads(result["detail"])["a10_reachable"], True)

    def test_missing_a10_block_reads_as_reachable(self):
        """An orchestrator too old to carry the block must not read as broken."""
        result = run_check_orchestrator(health_body(None))
        self.assertEqual(result["status"], "healthy")
        self.assertNotIn("A10 unreachable", result["message"])
        self.assertIs(json.loads(result["detail"])["a10_reachable"], True)


if __name__ == "__main__":
    unittest.main()
