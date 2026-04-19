#!/usr/bin/env bash
# smoke-test.sh — post-deployment validation for vm-service + VPN readiness contract
# Usage:
#   VM_SERVICE_URL=http://linux:3000 ./deploy/vm/smoke-test.sh
# Optional:
#   EXPECT_VPN_CONNECTED=true|false

set -euo pipefail

VM_SERVICE_URL="${VM_SERVICE_URL:-http://linux:3000}"
EXPECT_VPN_CONNECTED="${EXPECT_VPN_CONNECTED:-}"

echo "== Radiobox VM Smoke Test =="
echo "VM_SERVICE_URL=${VM_SERVICE_URL}"

status_json="$(curl -fsS "${VM_SERVICE_URL}/status")"
echo "[ok] /status reachable"

echo "$status_json" | grep -q '"status":"ok"' || {
  echo "[fail] /status did not report status=ok"
  echo "$status_json"
  exit 1
}

echo "[ok] /status reports status=ok"

vpn_json="$(curl -fsS "${VM_SERVICE_URL}/vm/vpn-readiness")"
echo "[ok] /vm/vpn-readiness reachable"

echo "$vpn_json" | grep -q '"connected"' || {
  echo "[fail] /vm/vpn-readiness missing connected field"
  echo "$vpn_json"
  exit 1
}

echo "$vpn_json" | grep -q '"last_check"' || {
  echo "[fail] /vm/vpn-readiness missing last_check field"
  echo "$vpn_json"
  exit 1
}

echo "[ok] VPN readiness payload shape is valid"

echo "VPN payload: $vpn_json"

if [[ -n "$EXPECT_VPN_CONNECTED" ]]; then
  connected_value="$(echo "$vpn_json" | sed -n 's/.*"connected":\(true\|false\).*/\1/p')"
  expected="false"
  if [[ "$EXPECT_VPN_CONNECTED" == "true" || "$EXPECT_VPN_CONNECTED" == "1" ]]; then
    expected="true"
  fi

  if [[ "$connected_value" != "$expected" ]]; then
    echo "[fail] expected connected=$expected but got connected=$connected_value"
    exit 1
  fi
  echo "[ok] connected flag matches EXPECT_VPN_CONNECTED=$EXPECT_VPN_CONNECTED"
fi

echo "[ok] Smoke test passed"
