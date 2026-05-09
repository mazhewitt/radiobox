#!/usr/bin/env bash
# whatsapp-list-groups.sh — list WhatsApp group JIDs known to the bridge.
#
# Run this on the host where the radiobox-whatsapp container is running. It
# reads the bridge's SQLite store (chats table) via `podman exec` and prints
# rows whose JID looks like a group (ends in @g.us).
#
# Use this to discover the JID for `radiobox_shopping_list_group_jid`. The Go
# bridge does NOT expose a list-chats HTTP endpoint, so we read the DB
# directly. The chats table is populated as the bridge observes messages —
# if a group does not appear in the output, send (or receive) a message in
# that group to register it.

set -euo pipefail

CONTAINER="${WHATSAPP_CONTAINER:-radiobox-whatsapp}"
DB_PATH="${WHATSAPP_DB_PATH:-/app/store/messages.db}"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--help]

Lists WhatsApp group JIDs from the bridge's SQLite store.

Environment overrides:
  WHATSAPP_CONTAINER   container name (default: radiobox-whatsapp)
  WHATSAPP_DB_PATH     SQLite path inside the container (default: /app/store/messages.db)
EOF
}

if [[ "${1:-}" == "--help" || "${1:-}" == "-h" ]]; then
    usage
    exit 0
fi

if ! command -v podman >/dev/null 2>&1; then
    echo "error: podman not found on this host" >&2
    exit 1
fi

if ! podman container exists "${CONTAINER}" 2>/dev/null; then
    echo "error: container ${CONTAINER} not found. Is the bridge deployed and running?" >&2
    exit 1
fi

# Use -cmd args instead of a heredoc so the script works when piped over SSH
# stdin (heredocs inside `bash -s` consume the rest of stdin and break).
podman exec "${CONTAINER}" sqlite3 "${DB_PATH}" \
    -cmd ".headers on" \
    -cmd ".mode column" \
    -cmd ".width 38 40" \
    "SELECT jid, name FROM chats WHERE jid LIKE '%@g.us' ORDER BY name COLLATE NOCASE;"
