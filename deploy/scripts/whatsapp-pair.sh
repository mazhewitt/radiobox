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
# Remote-side override flag consulted by radiobox-whatsapp-paired-check.sh
# (the unit's ExecCondition= gate, .scratch/whatsapp-bridge-stability/01).
# Unpaired, that gate declines a plain restart -- so this script must create
# the flag BEFORE restarting (else the restart itself gets declined). On the
# no-QR (exit 3) path it's removed immediately (nothing to scan). On success
# it's deliberately LEFT IN PLACE -- the human still needs to scan (and may
# need to re-run this script for a fresh code) -- and instead self-expires
# after ~15 min inside the check script itself, bounding the window without
# a mid-scan dead-end.
PAIRING_FLAG_REMOTE="${WHATSAPP_PAIRING_FLAG_REMOTE:-/run/radiobox-whatsapp.pairing}"

if ! command -v qrencode >/dev/null 2>&1; then
    echo "error: qrencode not installed (brew install qrencode)" >&2
    exit 1
fi

# A unit churned by repeated ExecCondition declines (unpaired, before this
# override existed / before a previous pairing attempt) may have consumed
# its StartLimitBurst and be sitting in start-limit-hit -- reset-failed
# clears that so the restart below isn't itself refused by the storm guard.
# Harmless no-op when the unit isn't in a failed state. MUST run before the
# pairing flag is created (moot otherwise: a start-limit-hit unit refuses
# the restart no matter what the ExecCondition gate says).
echo "Clearing any start-limit-hit state on ${SSH_TARGET}..."
ssh "${SSH_TARGET}" "sudo systemctl reset-failed radiobox-whatsapp.service || true"

echo "Enabling pairing override on ${SSH_TARGET}..."
ssh "${SSH_TARGET}" "sudo install -m 0644 /dev/null '${PAIRING_FLAG_REMOTE}'"

# On the no-QR (exit 3) path there is nothing to scan, so clear the override
# immediately -- no reason to leave the decline disabled. On SUCCESS we
# deliberately do NOT remove the flag here: the human still needs to scan
# (and may need to re-run this script if the code goes stale), so clearing
# it the instant this script exits would re-arm the ExecCondition decline
# mid-scan. Instead radiobox-whatsapp-paired-check.sh self-expires the flag
# after ~15 minutes, which bounds the override window without a dead-end.
cleanup_pairing_flag_on_no_qr() {
    ssh "${SSH_TARGET}" "sudo rm -f '${PAIRING_FLAG_REMOTE}'" >/dev/null 2>&1 || true
}

# Always restart the bridge to guarantee a fresh QR channel. Capture the
# REMOTE wall-clock at the same moment: the poll below anchors its journal
# window to this timestamp so a QR emitted by the OLD process life (codes
# rotate every ~20s right up to teardown) can never be captured and rendered
# stale. The remote clock matters — journalctl --since is evaluated on the
# remote host, and the laptop's clock may skew from the Pi's.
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
    cleanup_pairing_flag_on_no_qr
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

The pairing override on ${SSH_TARGET} stays enabled for ~15 minutes (it
self-expires — see radiobox-whatsapp-paired-check.sh) so re-running this
script to grab a fresh QR won't be declined by the paired-state gate. If
you need longer, just re-run this script again before the 15 minutes are up.

Rendered QR to ${QR_FILE}.

Scan it from the Jarvis iPhone (WhatsApp -> Settings -> Linked Devices ->
Link a Device). To halt the bridge while you sort out WhatsApp issues
(e.g. rate limit, linked-device cap), run the matching
'make stop-whatsapp-...' target.

Verify pairing succeeded with:
  ssh ${SSH_TARGET} 'curl -sS http://127.0.0.1:8092/api/health'
A 200 with "connected":true means the bridge is paired and ready.
EOF
