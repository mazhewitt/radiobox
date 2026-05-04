#!/usr/bin/env bash

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

# shellcheck disable=SC1091
source "$REPO_ROOT/deploy/lib/remote.sh"

MODE="${1:-all}"
LIMA_INSTANCE_NAME="${LIMA_INSTANCE_NAME:-radiobox-test-harness-lima}"
LIMA_ENV_FILE="${LIMA_ENV_FILE:-$REPO_ROOT/resolver/.env.lima}"
LIMA_VM_USER="${LIMA_VM_USER:-ubuntu}"
LIMA_VM_DEPLOY_PATH="${LIMA_VM_DEPLOY_PATH:-/home/$LIMA_VM_USER/resolver}"
LIMA_VM_TYPE="${LIMA_VM_TYPE:-vz}"
LIMA_VM_MEMORY_GIB="${LIMA_VM_MEMORY_GIB:-8}"
LIMA_KEEP_INSTANCE="${LIMA_KEEP_INSTANCE:-0}"
LIMA_REBUILD_IMAGES="${LIMA_REBUILD_IMAGES-resolver,orchestrator,piper,wakeword}"
LIMA_RESOLVER_HOST_PORT="${LIMA_RESOLVER_HOST_PORT:-13000}"
LIMA_STATIC_FORWARD_PORTS="${LIMA_STATIC_FORWARD_PORTS:-3000,8080,9222}"
LIMA_CLEAR_STALE_FORWARDERS="${LIMA_CLEAR_STALE_FORWARDERS:-1}"
UTM_ENV_FILE="${UTM_ENV_FILE:-$REPO_ROOT/resolver/.env}"
SKIP_UTM_E2E="${SKIP_UTM_E2E:-0}"
LIMA_CLEANUP_NEEDED=0
LIMA_RESOLVER_TUNNEL_PID=""
LIMA_REBUILT_SERVICES=()

ok() {
  echo "✓ $*"
}

section() {
  printf '\n==> %s\n' "$*"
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

require_file() {
  local file="$1"
  local message="$2"

  [[ -f "$file" ]] || die "$message"
}

persist_env_value() {
  local file="$1"
  local key="$2"
  local value="$3"
  local tmp_file

  tmp_file="$(mktemp)"
  awk -v key="$key" -v value="$value" '
    BEGIN { updated = 0 }
    $0 ~ "^" key "=" {
      print key "=" value
      updated = 1
      next
    }
    { print }
    END {
      if (!updated) {
        print key "=" value
      }
    }
  ' "$file" > "$tmp_file"
  mv "$tmp_file" "$file"
  ok "recorded $key=$value in $file"
}

validate_lima_instance_name() {
  if is_truthy "${ALLOW_CUSTOM_LIMA_CLEANUP:-0}"; then
    return 0
  fi

  case "$LIMA_INSTANCE_NAME" in
    radiobox-test-*|radiobox-lima-test-*|radiobox-test-harness-lima)
      return 0
      ;;
    *)
      die "Refusing to run disposable Lima tests with LIMA_INSTANCE_NAME='$LIMA_INSTANCE_NAME'. Use a radiobox-test-* name or set ALLOW_CUSTOM_LIMA_CLEANUP=1."
      ;;
  esac
}

lima_instance_status() {
  limactl list --format '{{.Name}} {{.Status}}' | awk -v name="$LIMA_INSTANCE_NAME" '$1 == name { print $2; exit }'
}

lima_instance_exists() {
  [[ -n "$(lima_instance_status)" ]]
}

ensure_reusable_lima_running() {
  local status

  status="$(lima_instance_status)"
  case "$status" in
    Running)
      echo "Reusing running Lima test instance: $LIMA_INSTANCE_NAME"
      ;;
    Stopped)
      section "Starting reusable Lima test instance: $LIMA_INSTANCE_NAME"
      limactl start "$LIMA_INSTANCE_NAME"
      ;;
    *)
      die "Reusable Lima instance '$LIMA_INSTANCE_NAME' exists but is in unsupported status '${status:-<unknown>}'."
      ;;
  esac
}

quote_args() {
  printf ' %q' "$@"
}

list_contains() {
  local needle="$1"
  local list="$2"

  [[ -z "$list" ]] && return 1

  local item
  local -a items

  IFS=',' read -ra items <<< "$list"
  for item in "${items[@]}"; do
    item="${item//[[:space:]]/}"
    if [[ "$item" == "$needle" || "$item" == "all" ]]; then
      return 0
    fi
  done

  return 1
}

service_for_image_label() {
  case "$1" in
    chromium) printf 'radiobox-bbc-chromium.service' ;;
    resolver) printf 'radiobox-resolver.service' ;;
    orchestrator) printf 'radiobox-orchestrator.service' ;;
    piper) printf 'radiobox-piper.service' ;;
    wakeword) printf 'radiobox-wakeword.service' ;;
    *) return 1 ;;
  esac
}

listening_pids_on_port() {
  local port="$1"

  lsof -nP -tiTCP:"$port" -sTCP:LISTEN 2>/dev/null | sort -u || true
}

pid_command() {
  local pid="$1"

  ps -p "$pid" -o command= 2>/dev/null || true
}

is_lima_forwarder_command() {
  local command="$1"
  local instance_dir="$HOME/.lima/$LIMA_INSTANCE_NAME/"
  local ssh_config="$HOME/.lima/$LIMA_INSTANCE_NAME/ssh.config"

  [[ "$command" == *"$instance_dir"* ]] && return 0
  [[ "$command" == *"$ssh_config"* ]] && return 0
  [[ "$command" == *"lima-${LIMA_INSTANCE_NAME}"* ]] && return 0
  [[ "$command" == *"hostagent"* && "$command" == *"$LIMA_INSTANCE_NAME"* ]] && return 0

  return 1
}

terminate_pid() {
  local pid="$1"

  kill "$pid" >/dev/null 2>&1 || return 0
  for _ in $(seq 1 20); do
    if ! kill -0 "$pid" >/dev/null 2>&1; then
      return 0
    fi
    sleep 0.1
  done
  kill -9 "$pid" >/dev/null 2>&1 || true
}

clear_lima_forwarders_for_port() {
  local port="$1"
  local label="$2"
  local pid
  local command
  local cleared=0

  while IFS= read -r pid; do
    [[ -n "$pid" ]] || continue
    command="$(pid_command "$pid")"
    if is_lima_forwarder_command "$command"; then
      log "clearing stale $label listener on 127.0.0.1:$port (pid $pid)"
      terminate_pid "$pid"
      cleared=1
      continue
    fi

    die "Port 127.0.0.1:$port is already held by pid $pid and does not look like a $LIMA_INSTANCE_NAME forwarder: ${command:-<unknown>}"
  done < <(listening_pids_on_port "$port")

  [[ "$cleared" == "0" ]] || ok "cleared stale $label listener on 127.0.0.1:$port"
}

clear_lima_static_forwarders() {
  local status="$1"
  local port
  local -a ports

  is_truthy "$LIMA_CLEAR_STALE_FORWARDERS" || return 0

  if is_truthy "$LIMA_KEEP_INSTANCE" && [[ "$status" == "Running" ]]; then
    return 0
  fi

  IFS=',' read -ra ports <<< "$LIMA_STATIC_FORWARD_PORTS"
  for port in "${ports[@]}"; do
    port="${port//[[:space:]]/}"
    [[ -n "$port" ]] || continue
    clear_lima_forwarders_for_port "$port" "Lima static port-forward"
  done
}

clear_lima_resolver_tunnel_forwarder() {
  local status="${1:-}"

  is_truthy "$LIMA_CLEAR_STALE_FORWARDERS" || return 0
  if is_truthy "$LIMA_KEEP_INSTANCE" && [[ "$status" == "Running" ]] && list_contains "$LIMA_RESOLVER_HOST_PORT" "$LIMA_STATIC_FORWARD_PORTS"; then
    return 0
  fi

  clear_lima_forwarders_for_port "$LIMA_RESOLVER_HOST_PORT" "resolver SSH tunnel"
}

build_lima_image() {
  local label="$1"
  local env_key="$2"
  local repository="$3"
  local default_tag="$4"
  local containerfile="$5"
  local context_dir="$6"
  shift 6

  local image_tag
  local image_ref
  local build_cmd
  local args=("$@")
  local build_args=()
  local force_rebuild=0
  local service_name

  image_tag="$(read_env_value "$LIMA_ENV_FILE" "$env_key" || true)"
  image_tag="${image_tag:-$default_tag}"
  image_ref="$repository:$image_tag"
  if list_contains "$label" "$LIMA_REBUILD_IMAGES"; then
    force_rebuild=1
  fi

  if [[ "$force_rebuild" == "0" ]] && run_remote_root "podman image exists $(printf '%q' "$image_ref")" >/dev/null 2>&1; then
    log "skipping Lima build for $image_ref (already present)"
  else
    log "building $image_ref inside Lima ($label)"
    if ((${#args[@]} > 0)); then
      build_args+=("${args[@]}")
    fi
    build_args+=(-t "$image_ref" -f "$containerfile" "$context_dir")
    build_cmd="podman build$(quote_args "${build_args[@]}")"
    run_remote_root "$build_cmd"
    ok "built $image_ref inside Lima"
    if service_name="$(service_for_image_label "$label")"; then
      LIMA_REBUILT_SERVICES+=("$service_name")
    fi
  fi

  persist_env_value "$LIMA_ENV_FILE" "$env_key" "$image_tag"
  run_remote_root "podman image exists $(printf '%q' "$image_ref")"
  ok "verified $image_ref on the Lima guest"
}

restart_rebuilt_lima_services() {
  local services=()
  local service
  local existing
  local found

  ((${#LIMA_REBUILT_SERVICES[@]} > 0)) || return 0

  for service in "${LIMA_REBUILT_SERVICES[@]}"; do
    found=0
    if ((${#services[@]} > 0)); then
      for existing in "${services[@]}"; do
        if [[ "$existing" == "$service" ]]; then
          found=1
          break
        fi
      done
    fi
    if [[ "$found" == "0" ]]; then
      services+=("$service")
    fi
  done

  log "restarting services for rebuilt Lima images: ${services[*]}"
  run_remote_root "systemctl daemon-reload && systemctl reset-failed$(quote_args "${services[@]}") >/dev/null 2>&1 || true; systemctl restart$(quote_args "${services[@]}")"
  ok "restarted services for rebuilt Lima images"
}

start_lima_resolver_tunnel() {
  local ssh_config="$HOME/.lima/$LIMA_INSTANCE_NAME/ssh.config"
  local resolver_url="http://127.0.0.1:$LIMA_RESOLVER_HOST_PORT"

  require_command ssh
  require_command curl
  [[ -f "$ssh_config" ]] || die "Lima SSH config not found at $ssh_config; cannot tunnel resolver live tests."

  ssh -F "$ssh_config" -o ExitOnForwardFailure=yes -N -L "127.0.0.1:${LIMA_RESOLVER_HOST_PORT}:127.0.0.1:3000" "lima-${LIMA_INSTANCE_NAME}" >/dev/null 2>&1 &
  LIMA_RESOLVER_TUNNEL_PID=$!

  for _ in $(seq 1 20); do
    if curl -fsS --max-time 2 "$resolver_url/health" >/dev/null 2>&1; then
      ok "Lima resolver tunnel is serving $resolver_url"
      return 0
    fi
    if ! kill -0 "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1; then
      die "Lima resolver tunnel exited before $resolver_url became reachable."
    fi
    sleep 1
  done

  die "Timed out waiting for Lima resolver tunnel at $resolver_url."
}

stop_lima_resolver_tunnel() {
  if [[ -n "$LIMA_RESOLVER_TUNNEL_PID" ]]; then
    kill "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    wait "$LIMA_RESOLVER_TUNNEL_PID" >/dev/null 2>&1 || true
    LIMA_RESOLVER_TUNNEL_PID=""
  fi
}

cleanup_lima() {
  local rc=$?

  stop_lima_resolver_tunnel

  if [[ "$LIMA_CLEANUP_NEEDED" != "1" ]]; then
    return "$rc"
  fi

  if is_truthy "$LIMA_KEEP_INSTANCE"; then
    echo "Keeping reusable Lima test instance: $LIMA_INSTANCE_NAME (LIMA_KEEP_INSTANCE=1)"
    LIMA_CLEANUP_NEEDED=0
    return "$rc"
  fi

  case "$LIMA_INSTANCE_NAME" in
    radiobox-test-*|radiobox-lima-test-*|radiobox-test-harness-lima)
      section "Cleaning up disposable Lima instance: $LIMA_INSTANCE_NAME"
      limactl stop "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
      limactl delete -f "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
      LIMA_CLEANUP_NEEDED=0
      ;;
    *)
      echo "ERROR: refusing to clean up non-test Lima instance '$LIMA_INSTANCE_NAME'" >&2
      return 1
      ;;
  esac

  return "$rc"
}

on_exit() {
  local rc=$?
  cleanup_lima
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
    python3 -m unittest discover -s deploy/vm/tests -t deploy/vm
  )
  ok "local isolated and mocked tests passed"
}

run_lima() {
  local VM_PROVIDER=lima
  local VM_INSTANCE_NAME="$LIMA_INSTANCE_NAME"
  local VM_USER="$LIMA_VM_USER"
  local VM_DEPLOY_PATH="$LIMA_VM_DEPLOY_PATH"
  local lima_status

  validate_lima_instance_name
  require_command limactl
  require_command lsof
  require_file "$LIMA_ENV_FILE" "$LIMA_ENV_FILE not found. Create it from resolver/.env with Lima-safe BBC/VPN/Ollama settings before running the Lima stage."

  section "Disposable Lima live integration stage"
  LIMA_CLEANUP_NEEDED=1
  lima_status="$(lima_instance_status)"
  clear_lima_resolver_tunnel_forwarder "$lima_status"

  if is_truthy "$LIMA_KEEP_INSTANCE" && [[ -n "$lima_status" ]]; then
    clear_lima_static_forwarders "$lima_status"
    ensure_reusable_lima_running
  else
    if [[ -n "$lima_status" ]]; then
      section "Removing stale disposable Lima instance before fresh run: $LIMA_INSTANCE_NAME"
      limactl stop -f "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
      limactl delete -f "$LIMA_INSTANCE_NAME" >/dev/null 2>&1 || true
    fi
    clear_lima_static_forwarders ""
    (
      cd "$REPO_ROOT"
      INSTANCE_NAME="$LIMA_INSTANCE_NAME" \
        VM_INSTANCE_NAME="$LIMA_INSTANCE_NAME" \
        VM_TYPE="$LIMA_VM_TYPE" \
        VM_MEMORY_GIB="$LIMA_VM_MEMORY_GIB" \
        VM_USER="$LIMA_VM_USER" \
        VM_DEPLOY_PATH="$LIMA_VM_DEPLOY_PATH" \
        WRITE_LOCAL_ENV=0 \
        RUN_SMOKE_TEST=0 \
        DEPLOY_RESOLVER=0 \
        python3 deploy/vm/bootstrap_lima_vm.py
    )
  fi

  section "Ensuring Podman is available in Lima"
  limactl shell "$LIMA_INSTANCE_NAME" -- sudo chmod 1777 /tmp
  limactl shell "$LIMA_INSTANCE_NAME" -- sudo bash -lc "command -v podman >/dev/null 2>&1 || (apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y podman uidmap)"

  section "Building satellite images inside Lima"
  build_lima_image chromium CHROMIUM_IMAGE_TAG localhost/radiobox-bbc-chromium "debian-trixie-$(date +%Y%m%d)" "$REPO_ROOT/resolver/chromium/Containerfile" "$REPO_ROOT/resolver/chromium"
  build_lima_image resolver RESOLVER_IMAGE_TAG localhost/radiobox-resolver "debian-trixie-$(date +%Y%m%d)" "$REPO_ROOT/resolver/Containerfile" "$REPO_ROOT/resolver" --platform=linux/arm64
  build_lima_image orchestrator ORCHESTRATOR_IMAGE_TAG localhost/radiobox-orchestrator "debian-bookworm-$(date +%Y%m%d)" "$REPO_ROOT/crates/radiobox-orchestrator/Containerfile" "$REPO_ROOT" --platform=linux/arm64 --ignorefile "$REPO_ROOT/crates/radiobox-orchestrator/.dockerignore"
  build_lima_image piper PIPER_IMAGE_TAG localhost/radiobox-piper "v1.0.0-$(date +%Y%m%d)" "$REPO_ROOT/tts/Containerfile" "$REPO_ROOT/tts" --platform=linux/arm64
  build_lima_image wakeword WAKEWORD_IMAGE_TAG localhost/radiobox-wakeword "v1.0.0-$(date +%Y%m%d)" "$REPO_ROOT/satellite/Containerfile" "$REPO_ROOT/satellite" --platform=linux/arm64

  section "Provisioning and verifying Lima satellite services"
  ENV_FILE="$LIMA_ENV_FILE" VM_PROVIDER=lima VM_INSTANCE_NAME="$LIMA_INSTANCE_NAME" VM_USER="$LIMA_VM_USER" VM_DEPLOY_PATH="$LIMA_VM_DEPLOY_PATH" bash "$REPO_ROOT/deploy/satellite/setup-lima.sh"
  restart_rebuilt_lima_services
  ENV_FILE="$LIMA_ENV_FILE" VM_PROVIDER=lima VM_INSTANCE_NAME="$LIMA_INSTANCE_NAME" VM_USER="$LIMA_VM_USER" VM_DEPLOY_PATH="$LIMA_VM_DEPLOY_PATH" bash "$REPO_ROOT/deploy/satellite/verify.sh"

  section "Resolver live integration tests against Lima"
  start_lima_resolver_tunnel
  (
    cd "$REPO_ROOT/resolver"
    VM_PROVIDER=lima VM_HOST=127.0.0.1 VM_USER="$LIMA_VM_USER" RESOLVER_URL="${LIMA_RESOLVER_URL:-http://127.0.0.1:$LIMA_RESOLVER_HOST_PORT}" RADIOBOX_LIVE_INTEGRATION=1 npm run test:integration:live
  )

  cleanup_lima
  ok "Lima live integration stage passed and disposable instance was removed"
}

load_utm_target() {
  require_file "$UTM_ENV_FILE" "$UTM_ENV_FILE not found. Set UTM_ENV_FILE or provide resolver/.env with VM_PROVIDER=ssh, VM_HOST, VM_USER, and optional VM_DEPLOY_PATH."

  VM_PROVIDER="${VM_PROVIDER:-$(read_env_value "$UTM_ENV_FILE" VM_PROVIDER || true)}"
  VM_PROVIDER="${VM_PROVIDER:-ssh}"
  VM_INSTANCE_NAME="${VM_INSTANCE_NAME:-$(read_env_value "$UTM_ENV_FILE" VM_INSTANCE_NAME || true)}"
  VM_HOST="${VM_HOST:-$(read_env_value "$UTM_ENV_FILE" VM_HOST || true)}"
  VM_USER="${VM_USER:-$(read_env_value "$UTM_ENV_FILE" VM_USER || true)}"
  VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-$(read_env_value "$UTM_ENV_FILE" VM_DEPLOY_PATH || true)}"

  if [[ "$VM_PROVIDER" != "ssh" ]]; then
    die "UTM e2e must use an already-running SSH target (VM_PROVIDER=ssh); got VM_PROVIDER='$VM_PROVIDER'."
  fi

  [[ -n "${VM_HOST:-}" ]] || die "UTM e2e requires VM_HOST in $UTM_ENV_FILE or the environment."
  [[ -n "${VM_USER:-}" ]] || die "UTM e2e requires VM_USER in $UTM_ENV_FILE or the environment."
  require_command ssh
  resolve_vm_provider

  if ! run_remote "true" >/dev/null 2>&1; then
    die "UTM target $VM_USER@$VM_HOST is not reachable. Start the developer-managed UTM VM and verify SSH before rerunning."
  fi
}

run_utm() {
  if is_truthy "$SKIP_UTM_E2E"; then
    echo "PARTIAL RUN: skipping UTM full audio/wake-word e2e because SKIP_UTM_E2E=1."
    echo "PARTIAL RUN: local and Lima stages do not validate full audio or wake-word end-to-end behaviour."
    return 0
  fi

  section "Developer-managed UTM full e2e stage"
  load_utm_target

  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/verify.sh"

  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-fixture-e2e.sh"
  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/tests/wakeword-stop-fixture-e2e.sh"
  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-fixture-e2e.sh"
  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-live-radio-fixture-e2e.sh"
  ENV_FILE="$UTM_ENV_FILE" VM_PROVIDER="$VM_PROVIDER" VM_HOST="$VM_HOST" VM_USER="$VM_USER" VM_DEPLOY_PATH="${VM_DEPLOY_PATH:-}" bash "$REPO_ROOT/deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh"

  ok "UTM full audio/wake-word e2e stage passed"
}

case "$MODE" in
  all)
    run_local
    run_lima
    run_utm
    ;;
  local)
    run_local
    ;;
  lima)
    run_lima
    ;;
  utm)
    run_utm
    ;;
  *)
    die "Usage: $0 [all|local|lima|utm]"
    ;;
esac
