#!/usr/bin/env bash
# whatsapp-pair.sh -- start the WhatsApp bridge on a host (if not already
# running), fetch the latest QR code from its journal, and render it locally
# as a PNG so it can be scanned without fitting ~33 rows of ASCII into a
# terminal. Run again to refresh the QR; run the matching `make stop-…`
# target to halt the bridge between attempts (e.g. to wait out a WhatsApp
# rate-limit).

set -euo pipefail

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <ssh-target>" >&2
    echo "  e.g. $0 mazhewitt@radiobox-pi" >&2
    exit 2
fi

SSH_TARGET="$1"
QR_FILE="${WHATSAPP_QR_FILE:-/tmp/whatsapp-qr.png}"

if ! command -v qrencode >/dev/null 2>&1; then
    echo "error: qrencode not installed (brew install qrencode)" >&2
    exit 1
fi

# Start the bridge if it isn't already active. systemd is idempotent here.
echo "Ensuring radiobox-whatsapp.service is started on ${SSH_TARGET}..."
ssh "${SSH_TARGET}" 'sudo systemctl start radiobox-whatsapp.service'

# Give the bridge a moment to emit its first QR after a cold start.
sleep 5

# Pull the most recent QR code payload from the journal. The bridge logs
# each QR as the literal text 2@<ref>,<ref>,<ref>,<ref> -- that string IS
# the QR's data; we just re-render it at a sane size locally.
QR=$(ssh "${SSH_TARGET}" \
    "sudo journalctl -u radiobox-whatsapp.service --since '1 min ago' --no-pager \
     | grep -oE '2@[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+' \
     | tail -1")

if [[ -z "${QR}" ]]; then
    echo "No QR in the last minute. Possible causes:" >&2
    echo "  - The bridge is already paired (check: curl http://127.0.0.1:8092/api/health)." >&2
    echo "  - The bridge gave up after ~6 rotations; restart it and retry:" >&2
    echo "      ssh ${SSH_TARGET} sudo systemctl restart radiobox-whatsapp.service" >&2
    exit 3
fi

echo "Latest QR payload (truncated): ${QR:0:60}..."
qrencode -t PNG -s 12 -m 4 -o "${QR_FILE}" "${QR}"

# Open the rendered PNG in the default image viewer (macOS / Linux best-effort).
if command -v open >/dev/null 2>&1; then
    open "${QR_FILE}"
elif command -v xdg-open >/dev/null 2>&1; then
    xdg-open "${QR_FILE}"
fi

cat <<EOF
Rendered QR to ${QR_FILE}.

Scan it from the Jarvis iPhone (WhatsApp -> Settings -> Linked Devices ->
Link a Device). Codes rotate every ~20s and expire after ~6 rotations. If
you need a fresh code, run this script again. To halt the bridge while you
sort out WhatsApp issues (e.g. rate limit, linked-device cap), run the
matching 'make stop-whatsapp-...' target.

Verify pairing succeeded with:
  ssh ${SSH_TARGET} 'curl -sS http://127.0.0.1:8092/api/health'
A 200 with "connected":true means the bridge is paired and ready.
EOF
