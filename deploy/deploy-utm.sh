#!/usr/bin/env bash
#
# Deploy the latest local build to a UTM dev VM via Ansible.
#
# UTM has no dedicated Ansible inventory entry — only `radiobox-lima` exists,
# parameterised by env vars (RADIOBOX_LIMA_SSH_*). This script reuses that
# inventory by overriding the host/port/user, and supplies a UTM-appropriate
# `ollama_base_url` so the orchestrator can reach the laptop's Ollama through
# the UTM bridge gateway.
#
# By default, this clears the cached image archives for the orchestrator and
# resolver so `image_delivery` rebuilds them from current source. Other
# components are reused from their cached tars unless --rebuild names them.
#
# Defaults (override by exporting before running):
#   UTM_VM_HOST=192.168.64.5            UTM bridge IP from the laptop
#   UTM_VM_USER=$USER
#   UTM_VM_PORT=22
#   UTM_OLLAMA_URL=http://192.168.64.1:11434   laptop, via UTM bridge gateway
#   REBUILD=orchestrator,resolver       components to force-rebuild;
#                                       REBUILD=all clears every cached tar

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

UTM_VM_HOST="${UTM_VM_HOST:-192.168.64.5}"
UTM_VM_USER="${UTM_VM_USER:-${USER}}"
UTM_VM_PORT="${UTM_VM_PORT:-22}"
UTM_OLLAMA_URL="${UTM_OLLAMA_URL:-http://192.168.64.1:11434}"
REBUILD="${REBUILD:-orchestrator,resolver}"

cache_dir="$REPO_ROOT/.cache/radiobox/images"

if [[ -d "$cache_dir" && -n "$REBUILD" ]]; then
  IFS=',' read -ra components <<< "$REBUILD"
  for c in "${components[@]}"; do
    c="$(echo "$c" | tr -d '[:space:]')"
    case "$c" in
      "")
        ;;
      all)
        echo "→ Clearing all cached image archives in $cache_dir"
        rm -f "$cache_dir"/*.tar
        ;;
      *)
        echo "→ Clearing cached '$c' image archives"
        rm -f "$cache_dir"/radiobox-"$c"-*.tar
        ;;
    esac
  done
fi

echo "→ Deploying to UTM at $UTM_VM_USER@$UTM_VM_HOST:$UTM_VM_PORT"
echo "→ Ollama URL (from UTM): $UTM_OLLAMA_URL"

cd "$REPO_ROOT"
RADIOBOX_LIMA_SSH_HOST="$UTM_VM_HOST" \
  RADIOBOX_LIMA_SSH_PORT="$UTM_VM_PORT" \
  RADIOBOX_LIMA_SSH_USER="$UTM_VM_USER" \
  ANSIBLE_CONFIG=deploy/ansible/ansible.cfg \
  ansible-playbook deploy/ansible/update.yml \
    --limit laptop_vms \
    -e ollama_base_url="$UTM_OLLAMA_URL"
