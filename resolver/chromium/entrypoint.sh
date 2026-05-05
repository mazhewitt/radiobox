#!/usr/bin/env bash

set -euo pipefail

cleanup() {
  if [[ -n "${chromium_pid:-}" ]]; then
    kill "$chromium_pid" 2>/dev/null || true
  fi

  if [[ -n "${relay_pid:-}" ]]; then
    kill "$relay_pid" 2>/dev/null || true
  fi
}

trap cleanup EXIT INT TERM

export LANG="${LANG:-en_GB.UTF-8}"
export LANGUAGE="${LANGUAGE:-en_GB:en}"
export TZ="${TZ:-Europe/London}"

xvfb-run -a /usr/bin/chromium \
  --remote-debugging-port=9223 \
  --remote-debugging-address=127.0.0.1 \
  --remote-allow-origins=* \
  --lang=en-GB \
  '--accept-lang=en-GB,en;q=0.9' \
  "$@" &
chromium_pid=$!

socat TCP-LISTEN:9222,bind=0.0.0.0,reuseaddr,fork TCP:127.0.0.1:9223 &
relay_pid=$!

wait -n "$chromium_pid" "$relay_pid"
exit 1