#!/usr/bin/env bash
# radiobox-whatsapp-paired-check.sh -- ExecCondition= gate for
# radiobox-whatsapp.service (.scratch/whatsapp-bridge-stability/01, decided
# 2026-07-21).
#
# Restart=always is right for a PAIRED bridge (self-heal a recoverable drop)
# but wrong for an UNPAIRED one: a logged-out session cannot be healed by
# restarting, so Restart=always just churns fresh QR-pairing handshakes
# forever (measured: 85 pointless handshakes/48h). This script is wired as
# the unit's ExecCondition= and permits a normal (re)start only when the
# whatsmeow store has at least one linked-device row.
#
# Exit code contract (systemd ExecCondition semantics):
#   0  -> permit the start
#   !0 -> decline; the unit ends up inactive/dead (NOT failed) -- the
#         desired quiet idle, no restart-storm counter consumed
#
# Fail-safe: any error probing the store (podman missing, image missing,
# store table missing, whatever) PERMITS the start. A broken gate must never
# brick a healthy paired bridge -- only a CONFIRMED zero-device store
# declines.
#
# Override: deploy/scripts/whatsapp-pair.sh creates a flag file at
# WHATSAPP_PAIRING_FLAG (default /run/radiobox-whatsapp.pairing -- tmpfs, so
# it can never survive a reboot and pairing mode is always deliberate) right
# before it restarts the unit, to intentionally start into QR mode. If the
# flag file exists and is FRESH (mtime within PAIRING_FLAG_TTL_MIN minutes,
# default 15), this script permits the start without touching podman at all.
# The window has to cover the human scan (and a possible re-run for a fresh
# QR code), not just the initial QR capture -- so whatsapp-pair.sh's success
# path deliberately leaves the flag in place rather than removing it, and
# this self-expiry is what bounds the override instead: a flag older than
# the TTL is deleted and ignored, falling through to the normal store probe.
# (whatsapp-pair.sh does still remove the flag itself on its own no-QR/exit-3
# path, since there's nothing left to scan for.)
#
# Unpaired sentinel (.scratch/whatsapp-bridge-stability/03): the script also
# maintains WHATSAPP_UNPAIRED_SENTINEL (default
# /var/lib/radiobox/whatsapp-state/unpaired, mounted read-only into the
# orchestrator) -- touched on a CONFIRMED 0-device store, removed on a
# confirmed positive count AND on a fresh pairing override (the operator is
# re-pairing; see that branch). The fail-safe paths (probe error, no image
# ref) leave it untouched: the device count is unknown there. The
# orchestrator reads it to say "WhatsApp is logged out and needs re-pairing"
# instead of the generic can't-reach reply. Sentinel I/O errors are ignored
# -- they must never change the start decision.
#
# Usage: radiobox-whatsapp-paired-check.sh <image-ref>
#   <image-ref>  the currently-tagged bridge image, e.g.
#                localhost/radiobox-whatsapp:v0.2.0-abcdef1-1 -- the Quadlet
#                template bakes this in as an argument at render time
#                (ExecCondition= runs a static installed script, so the tag
#                can't be read from a live Environment=).
#
# Store layout: the bridge writes ./store/whatsapp.db (whatsmeow auth --
# whatsmeow_device table) and ./store/messages.db (chats) -- see
# deploy/whatsapp/Containerfile. The named volume radiobox-whatsapp-data is
# mounted at /app/store inside the running container / /store here.

set -uo pipefail

VOLUME="${WHATSAPP_STORE_VOLUME:-radiobox-whatsapp-data}"
DB_PATH="${WHATSAPP_STORE_DB_PATH:-/store/whatsapp.db}"
PAIRING_FLAG="${WHATSAPP_PAIRING_FLAG:-/run/radiobox-whatsapp.pairing}"
PAIRING_FLAG_TTL_MIN="${WHATSAPP_PAIRING_FLAG_TTL_MIN:-15}"
UNPAIRED_SENTINEL="${WHATSAPP_UNPAIRED_SENTINEL:-/var/lib/radiobox/whatsapp-state/unpaired}"

log() { echo "whatsapp-paired-check: $*" >&2; }

if [[ -f "${PAIRING_FLAG}" ]]; then
    # `find ... -mmin +N` matches files LAST MODIFIED more than N minutes
    # ago -- a non-empty result means the flag is stale.
    if [[ -n "$(find "${PAIRING_FLAG}" -mmin "+${PAIRING_FLAG_TTL_MIN}" 2>/dev/null)" ]]; then
        log "pairing override flag stale (older than ${PAIRING_FLAG_TTL_MIN}m) -- deleting, falling through to store check"
        rm -f "${PAIRING_FLAG}"
    else
        log "pairing override flag present and fresh (${PAIRING_FLAG}) -- permitting"
        # Deliberate re-pair in progress: clear the unpaired sentinel now.
        # After a successful scan the bridge stays up and nothing re-runs
        # this check until the next unit start, so this is the only point
        # that can clear it -- a stale sentinel would make every later
        # transient bridge failure say "logged out". If the scan never
        # happens, the next real probe (after the flag TTL) re-writes it.
        rm -f "${UNPAIRED_SENTINEL}" 2>/dev/null || true
        exit 0
    fi
fi

IMAGE="${1:-}"
if [[ -z "${IMAGE}" ]]; then
    log "no image ref given -- permitting (fail-safe)"
    exit 0
fi

if ! command -v podman >/dev/null 2>&1; then
    log "podman not found -- permitting (fail-safe)"
    exit 0
fi

# --entrypoint sqlite3 is required: the bridge image's ENTRYPOINT is the
# whatsapp-bridge binary itself (deploy/whatsapp/Containerfile), so without
# the override "sqlite3 <db> <sql>" would be passed as ARGV to the bridge
# binary, not run as a shell command -- sqlite3 would never execute.
COUNT_RAW=$(podman run --rm -v "${VOLUME}:/store" --entrypoint sqlite3 "${IMAGE}" \
    "${DB_PATH}" 'SELECT count(*) FROM whatsmeow_device;' 2>/dev/null)
RC=$?

if [[ ${RC} -ne 0 ]]; then
    log "store probe failed (rc=${RC}) -- permitting (fail-safe)"
    exit 0
fi

COUNT="$(printf '%s' "${COUNT_RAW}" | tr -dc '0-9')"
if [[ -z "${COUNT}" ]]; then
    log "store probe returned non-numeric output (${COUNT_RAW}) -- permitting (fail-safe)"
    exit 0
fi

if [[ "${COUNT}" -gt 0 ]]; then
    log "store has ${COUNT} device(s) -- permitting"
    rm -f "${UNPAIRED_SENTINEL}" 2>/dev/null || true
    exit 0
fi

log "store has 0 device(s) -- declining (unpaired; no QR churn)"
{ mkdir -p "$(dirname "${UNPAIRED_SENTINEL}")" && touch "${UNPAIRED_SENTINEL}"; } 2>/dev/null || true
exit 1
