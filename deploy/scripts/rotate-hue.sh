#!/usr/bin/env bash
# Rotate the Hue Bridge app_key: re-pair the bridge and update the
# SOPS-encrypted inventory so the next deploy provisions the new key.
#
# Run interactively from the repo root (the pairing step needs you to press
# the bridge's physical link button). Invoked by `make rotate-hue`.
#
# Steps:
#   1. Run the pairing tool (writes ./hue-app-key.json).
#   2. Read the minted app_key + bridge_ip from that file.
#   3. Confirm before overwriting the stored secret.
#   4. `sops set` the two values into the chosen group's *.sops.yml.
#
# See docs/runbooks/hue-rekey.md.
set -euo pipefail

GROUP="${HUE_SOPS_GROUP:-pi}"
SOPS_FILE="deploy/ansible/inventory/group_vars/${GROUP}.sops.yml"
KEY_FILE="${HUE_OUT:-./hue-app-key.json}"

command -v sops >/dev/null 2>&1 || { echo "error: sops not found on PATH" >&2; exit 1; }
command -v jq   >/dev/null 2>&1 || { echo "error: jq not found on PATH" >&2; exit 1; }
[ -f "$SOPS_FILE" ] || { echo "error: $SOPS_FILE not found (set HUE_SOPS_GROUP)" >&2; exit 1; }

echo "==> Pairing the Hue bridge (press the link button when prompted) ..."
cargo run -p radiobox-orchestrator --bin radiobox-hue-pair -- --out "$KEY_FILE" ${ARGS:-}

[ -f "$KEY_FILE" ] || { echo "error: pairing did not produce $KEY_FILE" >&2; exit 1; }
APP_KEY="$(jq -er '.app_key'   "$KEY_FILE")"
BRIDGE_IP="$(jq -er '.bridge_ip' "$KEY_FILE")"
[ -n "$APP_KEY" ] || { echo "error: empty app_key in $KEY_FILE" >&2; exit 1; }

echo
echo "Minted app_key for bridge ${BRIDGE_IP} (…${APP_KEY: -6})."
read -r -p "Update ${SOPS_FILE} with this key? [y/N] " reply
case "$reply" in
  y|Y|yes|YES) ;;
  *) echo "aborted — stored secret unchanged."; exit 0 ;;
esac

sops set "$SOPS_FILE" '["hue_app_key"]'   "\"${APP_KEY}\""
sops set "$SOPS_FILE" '["hue_bridge_ip"]' "\"${BRIDGE_IP}\""

echo
echo "==> Updated ${SOPS_FILE}. Deploy with: make deploy-pi   (or deploy-utm)"
echo "    The new key is rendered to /var/lib/radiobox/hue/hue-app-key.json (0640)."
