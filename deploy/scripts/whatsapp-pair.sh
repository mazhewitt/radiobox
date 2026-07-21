#!/usr/bin/env bash
# whatsapp-pair.sh -- restart the WhatsApp bridge on a host to guarantee a
# fresh QR channel, fetch the latest QR code from its journal, and render it
# locally as a PNG so it can be scanned without fitting ~33 rows of ASCII
# into a terminal. Run again to refresh the QR; run the matching
# `make stop-…` target to halt the bridge between attempts (e.g. to wait
# out a WhatsApp rate-limit).

set -euo pipefail

if [[ $# -lt 1 ]]; then
    echo "Usage: $0 <ssh-target>" >&2
    echo "  e.g. $0 mazhewitt@radiobox-pi" >&2
    exit 2
fi

SSH_TARGET="$1"
QR_FILE="${WHATSAPP_QR_FILE:-/tmp/whatsapp-qr.png}"
WHATSAPP_QR_POLL_SECS="${WHATSAPP_QR_POLL_SECS:-30}"

if ! command -v qrencode >/dev/null 2>&1; then
    echo "error: qrencode not installed (brew install qrencode)" >&2
    exit 1
fi

# Always restart the bridge to guarantee a fresh QR channel. Capture the
# REMOTE wall-clock at the same moment: the poll below anchors its journal
# window to this timestamp so a QR emitted by the OLD process life (codes
# rotate every ~20s right up to teardown) can never be captured and rendered
# stale. The remote clock matters — journalctl --since is evaluated on the
# remote host, and the laptop's clock may skew from the Pi's.
#
# PENDING COUPLING (.scratch/whatsapp-bridge-stability/01, decided
# 2026-07-21): once the ExecCondition paired-state gate lands, an unpaired
# unit will DECLINE a plain restart unless the pairing path passes the
# override (planned: RADIOBOX_WA_PAIR_MODE=1 via env/drop-in). When 01 is
# implemented, this restart must set that override or pairing dead-ends here.
echo "Restarting radiobox-whatsapp.service on ${SSH_TARGET}..."
RESTART_TS=$(ssh "${SSH_TARGET}" \
    'sudo systemctl restart radiobox-whatsapp.service && date "+%Y-%m-%d %H:%M:%S"')

# Poll the journal for the bridge's QR payload.  The bridge logs each QR as
# the literal text 2@<ref>,<ref>,<ref>,<ref> -- that string IS the QR's data;
# we just re-render it at a sane size locally.
_POLL_INTERVAL=2
_ELAPSED=0
QR=""
while true; do
    sleep "$_POLL_INTERVAL"
    _ELAPSED=$(( _ELAPSED + _POLL_INTERVAL ))
    QR=$(ssh "${SSH_TARGET}" \
         "sudo journalctl -u radiobox-whatsapp.service --since '${RESTART_TS}' --no-pager \
          | grep -oE '2@[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+,[A-Za-z0-9+/=]+' \
          | tail -1" || true)
    if [[ -n "${QR}" ]]; then
        break
    fi
    if [[ "$_ELAPSED" -ge "$WHATSAPP_QR_POLL_SECS" ]]; then
        break
    fi
done

if [[ -z "${QR}" ]]; then
    echo "No QR appeared within ${WHATSAPP_QR_POLL_SECS}s. Possible causes:" >&2
    echo "   - The bridge is already paired (check: curl http://127.0.0.1:8092/api/health)." >&2
    echo "   - The bridge failed to start — check:" >&2
    echo "      ssh ${SSH_TARGET} sudo journalctl -u radiobox-whatsapp.service -n 50" >&2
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
⚠ SCAN WITHIN ~30 SECONDS — QR codes rotate every ~20s and expire
after ~6 rotations. If your phone says "Cannot link device right now",
the code went stale before you scanned it; just re-run this script
for a fresh one.

Rendered QR to ${QR_FILE}.

Scan it from the Jarvis iPhone (WhatsApp -> Settings -> Linked Devices ->
Link a Device). To halt the bridge while you sort out WhatsApp issues
(e.g. rate limit, linked-device cap), run the matching
'make stop-whatsapp-...' target.

Verify pairing succeeded with:
  ssh ${SSH_TARGET} 'curl -sS http://127.0.0.1:8092/api/health'
A 200 with "connected":true means the bridge is paired and ready.
EOF
