#!/usr/bin/env bash
#
# Restart a Lima VM with the QEMU mic-capture shim active.
#
# Required for slice-9 wake-word validation on the laptop dev path: Lima
# 2.x's default qemu wiring is -device hda-output (playback only); the shim
# rewrites it to hda-duplex so the guest exposes a /dev/snd/pcmC0Dxc capture
# PCM. macOS will prompt for microphone access for qemu-system-aarch64 the
# first time the VM tries to read from the audio device — grant it.
#
# Usage:
#   deploy/vm/restart-with-mic.sh [INSTANCE_NAME]
#
# Default INSTANCE_NAME is read from resolver/.env (VM_INSTANCE_NAME).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
SHIM_DIR="$SCRIPT_DIR/qemu-shims"
ENV_FILE="$REPO_ROOT/resolver/.env"

if [[ ! -x "$SHIM_DIR/qemu-system-aarch64" ]]; then
  echo "Error: shim missing or not executable at $SHIM_DIR/qemu-system-aarch64" >&2
  exit 1
fi

INSTANCE="${1:-}"
if [[ -z "$INSTANCE" && -f "$ENV_FILE" ]]; then
  INSTANCE="$(awk -F= '$1=="VM_INSTANCE_NAME"{sub(/^[^=]*=/,"",$0);print;exit}' "$ENV_FILE")"
fi
INSTANCE="${INSTANCE:-radiobox-lima-validate-qemu}"

echo "→ stopping $INSTANCE"
limactl stop "$INSTANCE" 2>&1 || true

echo "→ starting $INSTANCE with QEMU mic-capture shim on PATH"
PATH="$SHIM_DIR:$PATH" limactl start "$INSTANCE"

echo "→ waiting for guest ssh"
for _ in $(seq 1 30); do
  if limactl shell "$INSTANCE" -- true >/dev/null 2>&1; then
    break
  fi
  sleep 2
done

echo "→ confirming qemu argv now contains hda-duplex"
qemu_pid="$(pgrep -f "qemu-system-aarch64.*$INSTANCE" | head -1 || true)"
if [[ -n "$qemu_pid" ]]; then
  if ps -ww -p "$qemu_pid" -o command= | grep -q 'hda-duplex'; then
    echo "  ✓ hda-duplex active on qemu pid $qemu_pid"
  else
    echo "  ✗ hda-duplex NOT in qemu argv — the shim may not be on PATH (qemu pid $qemu_pid)" >&2
    exit 2
  fi
else
  echo "  ✗ no qemu-system-aarch64 process found for $INSTANCE" >&2
  exit 2
fi

echo "→ probing capture devices in guest"
limactl shell "$INSTANCE" -- bash -lc 'echo "--- arecord -l ---"; arecord -l 2>&1; echo "--- /proc/asound/pcm ---"; cat /proc/asound/pcm 2>/dev/null || true' || true

echo "✓ restart complete"
