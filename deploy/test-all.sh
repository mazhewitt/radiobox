#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

MODE="${1:-all}"
SKIP_UTM_E2E="${SKIP_UTM_E2E:-0}"
UTM_RESOLVER_HOST_PORT="${UTM_RESOLVER_HOST_PORT:-13000}"

UTM_RESOLVER_TUNNEL_PID=""

ok() {
  echo "✓ $*"
}

section() {
  printf '\n==> %s\n' "$*"
}

die() {
  echo "Error: $*" >&2
  exit 1
}

is_truthy() {
  case "${1:-}" in
    1|true|TRUE|yes|YES|on|ON)
      return 0
      ;;
    *)
      return 1
      ;;
  esac
}

require_command() {
  local cmd="$1"
  command -v "$cmd" >/dev/null 2>&1 || die "required command not found: $cmd"
}

start_utm_resolver_tunnel() {
  local utm_host="$1"
  local utm_port="$2"
  local utm_user="$3"
  local resolver_url="http://127.0.0.1:$UTM_RESOLVER_HOST_PORT"

  require_command ssh
  require_command curl

  ssh -o StrictHostKeyChecking=accept-new \
    -o ExitOnForwardFailure=yes \
    -p "$utm_port" \
    -N \
    -L "127.0.0.1:${UTM_RESOLVER_HOST_PORT}:127.0.0.1:3000" \
    "$utm_user@$utm_host" >/dev/null 2>&1 &
  UTM_RESOLVER_TUNNEL_PID=$!

  for _ in $(seq 1 20); do
    if curl -fsS --max-time 2 "$resolver_url/health" >/dev/null 2>&1; then
      ok "UTM resolver tunnel is serving $resolver_url"
      return 0
    fi
    if ! kill -0 "$UTM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1; then
      die "UTM resolver tunnel exited before $resolver_url became reachable."
    fi
    sleep 1
  done

  die "Timed out waiting for UTM resolver tunnel at $resolver_url."
}

stop_utm_resolver_tunnel() {
  if [[ -n "$UTM_RESOLVER_TUNNEL_PID" ]]; then
    kill "$UTM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    wait "$UTM_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    UTM_RESOLVER_TUNNEL_PID=""
  fi
}

on_exit() {
  local rc=$?
  stop_utm_resolver_tunnel
  exit "$rc"
}

trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

run_local() {
  section "Local isolated and mocked tests"
  (
    cd "$REPO_ROOT"
    cargo test
  )
  (
    cd "$REPO_ROOT/resolver"
    npm run build
    npm test
  )
  (
    cd "$REPO_ROOT"
    python3 -m unittest discover -s deploy/_lib/tests -t .
  )
  (
    # Hardware-free proof of the xvf_flash.sh Safe-Mode flash gate
    # (openspec xvf3800-48khz-audio-profile, task 5.5).
    cd "$REPO_ROOT"
    bash deploy/scripts/tests/test_xvf_flash.sh
  )
  ok "local isolated and mocked tests passed"
}

run_utm() {
  local utm_host
  local utm_port
  local utm_user
  local utm_provider

  if is_truthy "$SKIP_UTM_E2E"; then
    echo "PARTIAL RUN: skipping UTM full audio/wake-word e2e because SKIP_UTM_E2E=1."
    echo "PARTIAL RUN: this run validated local stages only and did not test full audio or wake-word end-to-end behaviour."
    return 0
  fi

  utm_provider="${UTM_VM_PROVIDER:-ssh}"
  utm_host="${UTM_VM_HOST:-${VM_HOST:-}}"
  utm_port="${UTM_VM_PORT:-${VM_PORT:-22}}"
  utm_user="${UTM_VM_USER:-${VM_USER:-}}"

  [[ -n "$utm_host" ]] || die "UTM stage requires UTM_VM_HOST or VM_HOST to point at the developer-managed SSH target."
  [[ -n "$utm_user" ]] || die "UTM stage requires UTM_VM_USER or VM_USER to identify the guest login user."

  section "Developer-managed UTM full e2e stage"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/verify.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-stop-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-live-radio-fixture-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh"
  # playback-intent-state-machine regression: false-wake bail releases
  # the duck within 2 s (cancel POST shortcut) and stop survives across
  # follow-up listen cycles (no `should_unpause_after` resurrection).
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wake-false-wake-resume-e2e.sh"
  VM_PROVIDER="$utm_provider" VM_HOST="$utm_host" VM_PORT="$utm_port" VM_USER="$utm_user" bash "$REPO_ROOT/deploy/satellite/tests/wake-stop-then-weather-e2e.sh"

  section "Resolver Tier 1 RSS live integration against UTM resolver"
  start_utm_resolver_tunnel "$utm_host" "$utm_port" "$utm_user"
  (
    cd "$REPO_ROOT/resolver"
    RESOLVER_URL="http://127.0.0.1:$UTM_RESOLVER_HOST_PORT" \
      RADIOBOX_LIVE_INTEGRATION=1 \
      npx vitest run tests/integration/podcast.integration.test.ts --no-file-parallelism
  )

  ok "UTM full audio/wake-word e2e stage passed"
}

case "$MODE" in
  all)
    run_local
    run_utm
    ;;
  local)
    run_local
    ;;
  utm)
    run_utm
    ;;
  *)
    die "Usage: $0 [all|local|utm]"
    ;;
esac
