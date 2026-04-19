#!/usr/bin/env bash
# smoke-test.sh — post-deployment validation for vm-service /health contract
# Usage:
#   VM_SERVICE_URL=http://linux:3000 ./deploy/vm/smoke-test.sh
# Optional:
#   EXPECT_VPN_CONNECTED=true|false

set -euo pipefail

VM_SERVICE_URL="${VM_SERVICE_URL:-http://linux:3000}"
EXPECT_VPN_CONNECTED="${EXPECT_VPN_CONNECTED:-}"

echo "== Radiobox VM Smoke Test =="
echo "VM_SERVICE_URL=${VM_SERVICE_URL}"

health_json="$(curl -fsS "${VM_SERVICE_URL}/health")"
echo "[ok] /health reachable"

echo "$health_json" | grep -q '"connected"' || {
  echo "[fail] /health missing vpn.connected field"
  echo "$health_json"
  exit 1
}

echo "$health_json" | grep -q '"last_check"' || {
  echo "[fail] /health missing vpn.last_check field"
  echo "$health_json"
  exit 1
}

echo "$health_json" | grep -q '"running"' || {
  echo "[fail] /health missing browser.running field"
  echo "$health_json"
  exit 1
}

echo "[ok] /health payload shape is valid"
echo "health payload: $health_json"

if [[ -n "$EXPECT_VPN_CONNECTED" ]]; then
  connected_value="$(echo "$health_json" | sed -n 's/.*"vpn":{[^}]*"connected":\(true\|false\).*/\1/p')"
  expected="false"
  if [[ "$EXPECT_VPN_CONNECTED" == "true" || "$EXPECT_VPN_CONNECTED" == "1" ]]; then
    expected="true"
  fi

  if [[ "$connected_value" != "$expected" ]]; then
    echo "[fail] expected vpn.connected=$expected but got vpn.connected=$connected_value"
    exit 1
  fi
  echo "[ok] vpn.connected matches EXPECT_VPN_CONNECTED=$EXPECT_VPN_CONNECTED"
fi

echo "[ok] Smoke test passed"
