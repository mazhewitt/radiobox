#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
SATELLITE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
LOG_DIR="$(mktemp -d)"
FIRST_LOG="$LOG_DIR/setup-first.log"
SECOND_LOG="$LOG_DIR/setup-second.log"

echo "→ Running first setup pass..."
bash "$SATELLITE_DIR/setup.sh" | tee "$FIRST_LOG"

echo "→ Running second setup pass..."
bash "$SATELLITE_DIR/setup.sh" | tee "$SECOND_LOG"

if grep -Eq '^→ (installing|pulling|writing|reloading|starting|restarting|binding|disabling|capturing)' "$SECOND_LOG"; then
  echo "Error: second setup pass still performed guest mutations. See $SECOND_LOG" >&2
  exit 1
fi

if ! grep -q '^✓ skipped' "$SECOND_LOG"; then
  echo "Error: second setup pass did not report any skipped guest steps. See $SECOND_LOG" >&2
  exit 1
fi

echo "✓ Idempotency check passed. Logs saved under $LOG_DIR"