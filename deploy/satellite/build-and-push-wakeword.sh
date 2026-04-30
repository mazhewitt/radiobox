#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ENV_FILE="$REPO_ROOT/resolver/.env"
WAKEWORD_DIR="$REPO_ROOT/satellite"
CONTAINERFILE="$WAKEWORD_DIR/Containerfile"
IMAGE_REPOSITORY="localhost/radiobox-wakeword"
DEFAULT_IMAGE_TAG="v1.0.0-$(date +%Y%m%d)"

source "$REPO_ROOT/deploy/lib/remote.sh"

ok() {
  echo "✓ $*"
}

if [[ ! -f "$ENV_FILE" ]]; then
  die "$ENV_FILE not found. Copy resolver/.env.example and fill in the VM values first."
fi

if [[ ! -f "$CONTAINERFILE" ]]; then
  die "$CONTAINERFILE not found. Create the wakeword Containerfile before building."
fi

VM_PROVIDER="$(read_env_value "$ENV_FILE" VM_PROVIDER || true)"
VM_INSTANCE_NAME="$(read_env_value "$ENV_FILE" VM_INSTANCE_NAME || true)"
VM_HOST="$(read_env_value "$ENV_FILE" VM_HOST || true)"
VM_USER="$(read_env_value "$ENV_FILE" VM_USER || true)"
WAKEWORD_IMAGE_TAG="$(read_env_value "$ENV_FILE" WAKEWORD_IMAGE_TAG || true)"

resolve_vm_provider
require_command podman

if [[ "$VM_PROVIDER" == "ssh" ]]; then
  require_command ssh
  require_command scp
fi

IMAGE_TAG="${WAKEWORD_IMAGE_TAG:-$DEFAULT_IMAGE_TAG}"
IMAGE_REF="$IMAGE_REPOSITORY:$IMAGE_TAG"

persist_image_tag() {
  local tmp_file

  tmp_file="$(mktemp)"
  awk -v new_tag="$IMAGE_TAG" '
    BEGIN { updated = 0 }
    /^WAKEWORD_IMAGE_TAG=/ {
      print "WAKEWORD_IMAGE_TAG=" new_tag
      updated = 1
      next
    }
    { print }
    END {
      if (!updated) {
        print "WAKEWORD_IMAGE_TAG=" new_tag
      }
    }
  ' "$ENV_FILE" > "$tmp_file"
  mv "$tmp_file" "$ENV_FILE"
  ok "recorded WAKEWORD_IMAGE_TAG=$IMAGE_TAG in $ENV_FILE"
}

build_image_if_needed() {
  if podman image exists "$IMAGE_REF"; then
    log "skipping local build for $IMAGE_REF (already present)"
    return 0
  fi

  log "building $IMAGE_REF"
  podman build --platform=linux/arm64 -t "$IMAGE_REF" -f "$CONTAINERFILE" "$WAKEWORD_DIR"
  ok "built $IMAGE_REF"
}

push_image_over_ssh() {
  log "streaming $IMAGE_REF to $(remote_target)"
  podman save "$IMAGE_REF" | ssh "$(remote_target)" "sudo podman load"
}

push_image_to_guest() {
  local archive_path
  local remote_archive

  archive_path="$(mktemp "${TMPDIR:-/tmp}/radiobox-wakeword.XXXXXX.tar")"
  remote_archive="/home/$VM_USER/.cache/radiobox-agent/$(basename "$archive_path")"

  cleanup_archive() {
    rm -f "$archive_path"
    run_remote_root "rm -f '$remote_archive'" >/dev/null 2>&1 || true
  }

  trap cleanup_archive EXIT

  log "saving $IMAGE_REF to $archive_path"
  podman save -o "$archive_path" "$IMAGE_REF"

  run_remote "install -d -m 700 '/home/$VM_USER/.cache/radiobox-agent'"
  if [[ "$VM_PROVIDER" == "lima" ]]; then
    limactl copy "$archive_path" "$VM_INSTANCE_NAME:$remote_archive"
  else
    scp "$archive_path" "$(remote_target):$remote_archive"
  fi

  log "loading $IMAGE_REF on $VM_INSTANCE_NAME"
  run_remote_root "podman load -i '$remote_archive'"
}

verify_remote_image() {
  run_remote_root "podman image exists '$IMAGE_REF'"
  ok "verified $IMAGE_REF on the guest"
}

restart_wakeword_service() {
  log "restarting radiobox-wakeword.service on guest"
  run_remote_root "systemctl daemon-reload && systemctl reset-failed radiobox-wakeword.service >/dev/null 2>&1 || true; systemctl restart radiobox-wakeword.service"
  ok "restarted radiobox-wakeword.service"
}

build_image_if_needed
persist_image_tag

if [[ "$VM_PROVIDER" == "lima" ]]; then
  push_image_to_guest
else
  push_image_over_ssh
fi

verify_remote_image
restart_wakeword_service
