"""Unit tests for deploy/vm/smoke_test.py.

Run from the repo root:
    python3 -m unittest discover -s deploy/vm/tests -t deploy/vm

Or directly:
    python3 deploy/vm/tests/test_smoke_test.py
"""

from __future__ import annotations

import io
import json
import sys
import unittest
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

import smoke_test  # noqa: E402


VALID_PAYLOAD = {
    "vpn": {
        "connected": True,
        "last_check": "2026-04-25T10:00:00Z",
        "country": "GB",
    },
    "browser": {"running": True, "pid": 1234},
}


class ValidateHealthPayloadTests(unittest.TestCase):
    def test_valid_payload_passes(self):
        smoke_test.validate_health_payload(VALID_PAYLOAD)

    def test_extra_fields_allowed(self):
        payload = json.loads(json.dumps(VALID_PAYLOAD))
        payload["vpn"]["future_field"] = "x"
        payload["browser"]["pid"] = 99
        payload["unrelated"] = {"foo": "bar"}
        smoke_test.validate_health_payload(payload)

    def test_non_dict_payload(self):
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "JSON object"):
            smoke_test.validate_health_payload([])

    def test_missing_vpn(self):
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "vpn object"):
            smoke_test.validate_health_payload({"browser": {"running": True}})

    def test_vpn_not_object(self):
        payload = {"vpn": "connected", "browser": {"running": True}}
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "vpn object"):
            smoke_test.validate_health_payload(payload)

    def test_missing_vpn_connected(self):
        payload = {
            "vpn": {"last_check": "2026-04-25T10:00:00Z"},
            "browser": {"running": True},
        }
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "vpn.connected"):
            smoke_test.validate_health_payload(payload)

    def test_missing_vpn_last_check(self):
        payload = {
            "vpn": {"connected": False},
            "browser": {"running": True},
        }
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "vpn.last_check"):
            smoke_test.validate_health_payload(payload)

    def test_missing_browser(self):
        payload = {"vpn": {"connected": False, "last_check": "x"}}
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "browser object"):
            smoke_test.validate_health_payload(payload)

    def test_missing_browser_running(self):
        payload = {
            "vpn": {"connected": False, "last_check": "x"},
            "browser": {"pid": 1},
        }
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "browser.running"):
            smoke_test.validate_health_payload(payload)


class ParseExpectedVpnConnectedTests(unittest.TestCase):
    def test_none(self):
        self.assertIsNone(smoke_test.parse_expected_vpn_connected(None))

    def test_empty_string(self):
        self.assertIsNone(smoke_test.parse_expected_vpn_connected(""))

    def test_truthy_values(self):
        for raw in ("true", "TRUE", "True", "1", "yes", "  true  "):
            self.assertTrue(
                smoke_test.parse_expected_vpn_connected(raw),
                f"{raw!r} should parse as True",
            )

    def test_falsy_values(self):
        for raw in ("false", "0", "no", "anything-else"):
            self.assertFalse(
                smoke_test.parse_expected_vpn_connected(raw),
                f"{raw!r} should parse as False",
            )


class CheckVpnConnectedTests(unittest.TestCase):
    def test_match_true(self):
        smoke_test.check_vpn_connected({"vpn": {"connected": True}}, True)

    def test_match_false(self):
        smoke_test.check_vpn_connected({"vpn": {"connected": False}}, False)

    def test_mismatch_expects_true(self):
        with self.assertRaisesRegex(
            smoke_test.SmokeTestError, "expected vpn.connected=true.*got vpn.connected=false"
        ):
            smoke_test.check_vpn_connected({"vpn": {"connected": False}}, True)

    def test_mismatch_expects_false(self):
        with self.assertRaisesRegex(
            smoke_test.SmokeTestError, "expected vpn.connected=false.*got vpn.connected=true"
        ):
            smoke_test.check_vpn_connected({"vpn": {"connected": True}}, False)

    def test_missing_vpn_connected_treated_as_mismatch(self):
        with self.assertRaisesRegex(smoke_test.SmokeTestError, "vpn.connected"):
            smoke_test.check_vpn_connected({"vpn": {}}, True)


class _FakeResponse:
    def __init__(self, body: str):
        self._body = body.encode("utf-8")

    def read(self) -> bytes:
        return self._body

    def __enter__(self):
        return self

    def __exit__(self, *exc_info):
        return False


class RunTests(unittest.TestCase):
    def test_run_passes_with_valid_payload(self):
        with patch.object(smoke_test, "fetch_health", return_value=VALID_PAYLOAD):
            with patch("sys.stdout", new_callable=io.StringIO) as out:
                rc = smoke_test.run("http://vm:3000", None)
        self.assertEqual(rc, 0)
        self.assertIn("Smoke test passed", out.getvalue())

    def test_run_fails_when_health_unreachable(self):
        import urllib.error

        with patch.object(
            smoke_test,
            "fetch_health",
            side_effect=urllib.error.URLError("connection refused"),
        ):
            with patch("sys.stderr", new_callable=io.StringIO) as err:
                with patch("sys.stdout", new_callable=io.StringIO):
                    rc = smoke_test.run("http://vm:3000", None)
        self.assertEqual(rc, 1)
        self.assertIn("/health unreachable", err.getvalue())

    def test_run_fails_when_payload_invalid(self):
        with patch.object(
            smoke_test, "fetch_health", return_value={"vpn": {}, "browser": {}}
        ):
            with patch("sys.stderr", new_callable=io.StringIO):
                with patch("sys.stdout", new_callable=io.StringIO):
                    rc = smoke_test.run("http://vm:3000", None)
        self.assertEqual(rc, 1)

    def test_run_checks_expected_vpn_connected(self):
        with patch.object(smoke_test, "fetch_health", return_value=VALID_PAYLOAD):
            with patch("sys.stdout", new_callable=io.StringIO):
                rc = smoke_test.run("http://vm:3000", "true")
        self.assertEqual(rc, 0)

    def test_run_fails_on_vpn_connected_mismatch(self):
        payload = json.loads(json.dumps(VALID_PAYLOAD))
        payload["vpn"]["connected"] = False
        with patch.object(smoke_test, "fetch_health", return_value=payload):
            with patch("sys.stderr", new_callable=io.StringIO) as err:
                with patch("sys.stdout", new_callable=io.StringIO):
                    rc = smoke_test.run("http://vm:3000", "true")
        self.assertEqual(rc, 1)
        self.assertIn("expected vpn.connected=true", err.getvalue())


class FetchHealthTests(unittest.TestCase):
    def test_appends_health_path_and_parses_json(self):
        captured: dict[str, str] = {}

        def fake_urlopen(req, timeout):
            captured["url"] = req.full_url
            captured["timeout"] = timeout
            return _FakeResponse(json.dumps(VALID_PAYLOAD))

        with patch("urllib.request.urlopen", side_effect=fake_urlopen):
            result = smoke_test.fetch_health("http://vm:3000")
        self.assertEqual(captured["url"], "http://vm:3000/health")
        self.assertEqual(result, VALID_PAYLOAD)

    def test_strips_trailing_slash(self):
        captured: dict[str, str] = {}

        def fake_urlopen(req, timeout):
            captured["url"] = req.full_url
            return _FakeResponse(json.dumps(VALID_PAYLOAD))

        with patch("urllib.request.urlopen", side_effect=fake_urlopen):
            smoke_test.fetch_health("http://vm:3000/")
        self.assertEqual(captured["url"], "http://vm:3000/health")


if __name__ == "__main__":
    unittest.main()
