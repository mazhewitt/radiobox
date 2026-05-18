#!/usr/bin/env bash
# Unified log tailer for one voice turn.
#
# Streams logs from every component a single /listen turn touches and
# merges them into one terminal pane, prefixed by layer (WAKE / ASR /
# ROUTE / TTS / PLAYBACK / etc.) and host. Designed for live debugging
# during `make test-utm`, `make deploy-pi`, or any wake-word smoke test.
#
# Usage: ./scripts/trace.sh {pi|utm}
#
# Correlator: every component emits structured spans tagged with
# `radiobox.span/v1` JSON lines carrying `turn_id`. Grep one turn out
# of the merged stream with `| grep <turn-id-prefix>`.
#
# Hosts/containers reached per target:
#   pi  → Pi    : radiobox-orchestrator, radiobox-wakeword, radiobox-piper,
#                 radiobox-resolver (podman logs -f)
#         Studio: /usr/local/var/log/radiobox-asr-server.out.log (tail -F)
#   utm → VM    : same four containers
#         Laptop: ASR runs bare via `make asr-server-dev`; no remote tail.
#
# Override hosts via env: RADIOBOX_PI_HOST, RADIOBOX_PI_SSH_USER,
# UTM_VM_HOST, UTM_VM_USER, MACSTUDIO_HOST, MACSTUDIO_USER.

set -uo pipefail

TARGET="${1:-}"
if [[ "$TARGET" != "pi" && "$TARGET" != "utm" ]]; then
  echo "usage: $0 {pi|utm}" >&2
  exit 2
fi

# ANSI colour codes per layer (TTY only).
if [[ -t 1 ]]; then
  C_WAKE=$'\e[35m'     # magenta
  C_ASR=$'\e[36m'      # cyan
  C_ROUTE=$'\e[33m'    # yellow
  C_TTS=$'\e[32m'      # green
  C_PLAY=$'\e[34m'     # blue
  C_HOST=$'\e[90m'     # grey
  C_RESET=$'\e[0m'
else
  C_WAKE=""; C_ASR=""; C_ROUTE=""; C_TTS=""; C_PLAY=""; C_HOST=""; C_RESET=""
fi

# Tag each incoming line with a layer label by matching component+stage
# or substring. The tailer is best-effort: lines that don't match a
# known pattern still pass through, labelled `LOG`.
tag_stream() {
  local host="$1" container="$2"
  local prefix_color="$C_HOST"
  awk -v host="$host" -v container="$container" \
      -v cw="$C_WAKE" -v ca="$C_ASR" -v cr="$C_ROUTE" \
      -v ct="$C_TTS" -v cp="$C_PLAY" -v cend="$C_RESET" \
      -v ch="$C_HOST" '
    {
      layer = "LOG"; col = ""
      if ($0 ~ /wake\./ || $0 ~ /wakeword/ || container == "radiobox-wakeword") { layer="WAKE"; col=cw }
      else if ($0 ~ /voice\.asr/ || $0 ~ /radiobox-asr-server/ || $0 ~ /Transcribe/) { layer="ASR"; col=ca }
      else if ($0 ~ /orch\.route/ || $0 ~ /skill_router/ || $0 ~ /picker/ || $0 ~ /aggregator/) { layer="ROUTE"; col=cr }
      else if ($0 ~ /orch\.tts/ || $0 ~ /piper/ || container == "radiobox-piper") { layer="TTS"; col=ct }
      else if ($0 ~ /resolver\./ || $0 ~ /play-canned/ || container == "radiobox-resolver") { layer="PLAYBACK"; col=cp }
      printf("%s[%s/%s]%s %s%-8s%s %s\n", ch, host, container, cend, col, layer, cend, $0)
      fflush()
    }
  '
}

PIDS=()

start_tail() {
  local host="$1" container="$2" cmd="$3"
  # shellcheck disable=SC2029
  ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=4 \
      "$host" "$cmd" 2>&1 | tag_stream "$host" "$container" &
  PIDS+=($!)
}

cleanup() {
  for pid in "${PIDS[@]}"; do
    kill "$pid" 2>/dev/null || true
  done
}
trap cleanup EXIT INT TERM

case "$TARGET" in
  pi)
    PI_USER="${RADIOBOX_PI_SSH_USER:-mazhewitt}"
    PI_HOST_NAME="${RADIOBOX_PI_HOST:-radiobox-pi}"
    PI_SSH="${PI_USER}@${PI_HOST_NAME}"
    MS_USER="${MACSTUDIO_USER:-mazhewitt}"
    MS_HOST_NAME="${MACSTUDIO_HOST:-192.168.1.117}"
    MS_SSH="${MS_USER}@${MS_HOST_NAME}"

    echo "tracing pi: ${PI_SSH} (orchestrator/wakeword/piper/resolver) + ${MS_SSH} (ASR)"
    for c in radiobox-orchestrator radiobox-wakeword radiobox-piper radiobox-resolver; do
      start_tail "$PI_SSH" "$c" "sudo podman logs -f --tail=0 $c"
    done
    start_tail "$MS_SSH" "asr-server" \
      "tail -F /usr/local/var/log/radiobox-asr-server.out.log /usr/local/var/log/radiobox-asr-server.err.log"
    ;;

  utm)
    UTM_USER="${UTM_VM_USER:-mazdahewitt}"
    UTM_HOST_NAME="${UTM_VM_HOST:-192.168.64.5}"
    UTM_SSH="${UTM_USER}@${UTM_HOST_NAME}"

    echo "tracing utm: ${UTM_SSH} (orchestrator/wakeword/piper/resolver). Laptop ASR (bare \`make asr-server-dev\`) — tail its terminal separately."
    for c in radiobox-orchestrator radiobox-wakeword radiobox-piper radiobox-resolver; do
      start_tail "$UTM_SSH" "$c" "sudo podman logs -f --tail=0 $c"
    done
    ;;
esac

wait
