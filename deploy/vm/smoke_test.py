#!/usr/bin/env python3
"""Post-deployment validation for the vm-service /health contract.

Usage:
    VM_SERVICE_URL=http://linux:3000 ./deploy/vm/smoke_test.py

Optional:
    EXPECT_VPN_CONNECTED=true|false
"""

from __future__ import annotations

import json
import os
import sys
import urllib.error
import urllib.request


class SmokeTestError(Exception):
    pass


def validate_health_payload(payload: object) -> None:
    if not isinstance(payload, dict):
        raise SmokeTestError("/health did not return a JSON object")

    vpn = payload.get("vpn")
    if not isinstance(vpn, dict):
        raise SmokeTestError("/health missing vpn object")
    if "connected" not in vpn:
        raise SmokeTestError("/health missing vpn.connected field")
    if "last_check" not in vpn:
        raise SmokeTestError("/health missing vpn.last_check field")

    browser = payload.get("browser")
    if not isinstance(browser, dict):
        raise SmokeTestError("/health missing browser object")
    if "running" not in browser:
        raise SmokeTestError("/health missing browser.running field")


def parse_expected_vpn_connected(value: str | None) -> bool | None:
    if value is None or value == "":
        return None
    return value.strip().lower() in ("true", "1", "yes")


def check_vpn_connected(payload: dict, expected: bool) -> None:
    actual = payload.get("vpn", {}).get("connected")
    if actual != expected:
        raise SmokeTestError(
            f"expected vpn.connected={str(expected).lower()} but got "
            f"vpn.connected={str(actual).lower()}"
        )


def fetch_health(url: str, timeout: float = 10.0) -> object:
    req = urllib.request.Request(url.rstrip("/") + "/health")
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        body = resp.read().decode("utf-8")
    return json.loads(body)


def run(url: str, expected_vpn_connected_raw: str | None) -> int:
    print("== Radiobox VM Smoke Test ==")
    print(f"VM_SERVICE_URL={url}")

    try:
        payload = fetch_health(url)
    except (urllib.error.URLError, OSError) as exc:
        print(f"[fail] /health unreachable: {exc}", file=sys.stderr)
        return 1
    except json.JSONDecodeError as exc:
        print(f"[fail] /health returned non-JSON: {exc}", file=sys.stderr)
        return 1
    print("[ok] /health reachable")

    try:
        validate_health_payload(payload)
    except SmokeTestError as exc:
        print(f"[fail] {exc}", file=sys.stderr)
        print(json.dumps(payload), file=sys.stderr)
        return 1
    print("[ok] /health payload shape is valid")
    print(f"health payload: {json.dumps(payload)}")

    expected = parse_expected_vpn_connected(expected_vpn_connected_raw)
    if expected is not None:
        try:
            check_vpn_connected(payload, expected)
        except SmokeTestError as exc:
            print(f"[fail] {exc}", file=sys.stderr)
            return 1
        print(
            f"[ok] vpn.connected matches EXPECT_VPN_CONNECTED={expected_vpn_connected_raw}"
        )

    print("[ok] Smoke test passed")
    return 0


def main() -> int:
    url = os.environ.get("VM_SERVICE_URL", "http://linux:3000")
    expected_raw = os.environ.get("EXPECT_VPN_CONNECTED")
    return run(url, expected_raw)


if __name__ == "__main__":
    sys.exit(main())
