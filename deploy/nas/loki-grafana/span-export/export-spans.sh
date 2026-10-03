#!/bin/sh
# Span-archive exporter — the agent/SQL analytics surface.
#
# Why this exists (and why it runs on the NAS, not the Pi): the original design
# had Grafana Alloy fork radiobox.span/v1 journal lines to an NDJSON file on a
# NAS share. Alloy's Loki pipeline has NO local-file sink — it terminates only
# at loki.write (remote Loki) or loki.echo (stderr debug) — so that is not
# buildable. But the spans are already in Loki (they are journal lines the Pi's
# Alloy pushes), and they are already clean JSON (satellite/src/span.py). So we
# export them back OUT of Loki here, on a schedule, into a date-partitioned
# NDJSON archive on a NAS share that DuckDB reads as typed columns. The Pi side
# stays journal->Loki only — no Pi application changes.
#
# Each radiobox.span/v1 record looks like:
#   {"ts":"...Z","schema":"radiobox.span/v1","turn_id":"...","component":"satellite",
#    "stage":"wake.capture","t_start_unix_ns":...,"dur_ms":...,"ok":true,
#    "attrs":{"wake_confidence":0.873,"wake_model":"hey_jarvis",...}}
# Measurements live under `attrs` (e.g. attrs.wake_confidence). See README.md
# §"Span archive" for the DuckDB query recipe.
#
# Dedup across overlapping windows: we track the max Loki entry timestamp (ns)
# exported so far in a state file and only append entries newer than that.

set -eu

LOKI_URL="${LOKI_URL:-http://loki:3100}"
EXPORT_INTERVAL_SECONDS="${EXPORT_INTERVAL_SECONDS:-300}"
EXPORT_WINDOW="${EXPORT_WINDOW:-10m}"
# Selector matches ONLY bare-JSON span lines: a line that STARTS with `{` and
# contains radiobox.span/v1 (the `^\{` anchor). This is deliberate — it
# excludes Ansible's "Invoked with cmd=… radiobox.span/v1 …" debug lines
# (deploy noise), which mention the schema string but are not spans. ALL
# components emit spans as bare JSON to their log stream (satellite span.py,
# resolver span.ts stderr fallback, and — since 2026-07-21, change
# 2026-07-21-span-bare-json-emission — the Rust orchestrator, which
# previously wrapped spans in a tracing "<ts> INFO radiobox.span:" prefix
# this selector rejected). The latency-observability spec now mandates the
# no-prefix invariant this anchor depends on.
# NOTE: do NOT inline a brace-containing default in ${SPAN_SELECTOR:-...} — the
# first `}` of a LogQL stream selector prematurely closes the parameter
# expansion and corrupts the query. Default in a separate step instead.
SPAN_SELECTOR="${SPAN_SELECTOR:-}"
[ -n "$SPAN_SELECTOR" ] || SPAN_SELECTOR='{job="systemd-journal"} |~ `^\{.*radiobox\.span/v1`'
RETENTION_DAYS="${RETENTION_DAYS:-90}"
ARCHIVE_DIR="${ARCHIVE_DIR:-/spans}"
STATE_FILE="${ARCHIVE_DIR}/.export-state"
QUERY_LIMIT="${QUERY_LIMIT:-5000}"
# Liveness file touched every loop tick (whether or not spans were appended);
# compose's healthcheck fails when it is >15 min old. Not .export-state: that
# is only rewritten when spans land, so quiet nights would read as unhealthy.
LIVENESS_FILE="${LIVENESS_FILE:-/tmp/span-export.alive}"
HEARTBEAT_HOST="${HEARTBEAT_HOST:-aduki-nas}"

# Dependencies (curl, jq, and GNU date for "-90 days" pruning — busybox date
# can't do that arithmetic). The shipped image (span-export/Dockerfile) bakes
# these in, so this block is a NO-OP there and needs no network at start. The
# install path only runs on a bare alpine base (e.g. a quick local test).
if command -v curl >/dev/null 2>&1 && command -v jq >/dev/null 2>&1 \
   && date -u -d "-1 days" +%Y-%m-%d >/dev/null 2>&1; then
  echo "[span-export] curl + jq + GNU date present (baked image), skipping install"
else
  echo "[span-export] installing curl, jq, coreutils ..."
  apk add --no-cache curl jq coreutils >/dev/null 2>&1 || {
    echo "[span-export] apk add failed; retrying once after update" >&2
    apk update >/dev/null 2>&1 || true
    apk add --no-cache curl jq coreutils >/dev/null 2>&1
  }
fi

mkdir -p "$ARCHIVE_DIR"

window_to_ns() {
  # Convert a Go-duration-ish window (e.g. 10m, 2h, 30s) to nanoseconds.
  v="$1"; n="${v%[smh]}"; u="${v#$n}"
  case "$u" in
    s) echo $(( n * 1000000000 )) ;;
    m) echo $(( n * 60 * 1000000000 )) ;;
    h) echo $(( n * 3600 * 1000000000 )) ;;
    *) echo $(( n * 60 * 1000000000 )) ;;  # default minutes
  esac
}

prune_old_partitions() {
  cutoff="$(date -u -d "-${RETENTION_DAYS} days" +%Y-%m-%d 2>/dev/null || echo '')"
  [ -n "$cutoff" ] || return 0
  for d in "$ARCHIVE_DIR"/date=*; do
    [ -d "$d" ] || continue
    day="${d##*date=}"
    # YYYY-MM-DD sorts lexically == chronologically.
    if [ "$day" \< "$cutoff" ]; then
      echo "[span-export] pruning $d (older than ${RETENTION_DAYS}d cutoff $cutoff)"
      rm -rf "$d"
    fi
  done
}

# Returns 1 on a failed Loki query (no response / non-success status) so the
# loop reports tick_ok=false in the heartbeat; the loop's || keeps it running.
export_once() {
  now_ns="$(date +%s)000000000"
  window_ns="$(window_to_ns "$EXPORT_WINDOW")"
  # State is "<last_max_ns> <n_at_last_max>": the most recent Loki entry ns we
  # exported, and how many entries shared exactly that ns. Loki entry timestamps
  # are NOT unique (multiple spans can land in the same ns), so a naive
  # "start = last_max + 1" cursor would silently drop any sibling entries at the
  # boundary ns. Instead we resume INCLUSIVE at last_max and skip the first
  # n_at_last_max entries we already wrote at that ns (forward order => they come
  # first). This neither drops nor duplicates the boundary.
  last_max=0
  n_at_last_max=0
  if [ -f "$STATE_FILE" ]; then
    last_max="$(awk '{print $1+0}' "$STATE_FILE" 2>/dev/null || echo 0)"
    n_at_last_max="$(awk '{print $2+0}' "$STATE_FILE" 2>/dev/null || echo 0)"
  fi

  start_ns=$(( now_ns - window_ns ))
  if [ "$last_max" -gt "$start_ns" ]; then
    start_ns="$last_max"          # inclusive resume at the boundary ns
  else
    n_at_last_max=0               # window moved past the boundary; nothing to skip
  fi

  # Bounded: a Loki response that stalls mid-body (2026-09-13) hung this call
  # for 18 days with no --max-time — container "Up", archive frozen. A failed
  # tick just retries in EXPORT_INTERVAL_SECONDS; a hung one never does.
  resp="$(curl -sG --connect-timeout 10 --max-time 120 "${LOKI_URL}/loki/api/v1/query_range" \
    --data-urlencode "query=${SPAN_SELECTOR}" \
    --data-urlencode "start=${start_ns}" \
    --data-urlencode "end=${now_ns}" \
    --data-urlencode "limit=${QUERY_LIMIT}" \
    --data-urlencode "direction=forward" 2>/dev/null || echo '')"

  if [ -z "$resp" ]; then
    echo "[span-export] no response from Loki at ${LOKI_URL} (will retry next tick)" >&2
    return 1
  fi

  status="$(printf '%s' "$resp" | jq -r '.status // "error"' 2>/dev/null || echo error)"
  if [ "$status" != "success" ]; then
    echo "[span-export] Loki query not successful: $(printf '%s' "$resp" | head -c 200)" >&2
    return 1
  fi

  # Emit "<ns>\t<YYYY-MM-DD>\t<raw span json line>" per entry, forward-ordered.
  printf '%s' "$resp" | jq -r '
    .data.result[].values[]
    | "\(.[0])\t\(.[0]|tonumber/1000000000|floor|gmtime|strftime("%Y-%m-%d"))\t\(.[1])"
  ' 2>/dev/null > /tmp/span-batch.tsv || true

  total="$(wc -l < /tmp/span-batch.tsv 2>/dev/null | tr -d ' ' || echo 0)"
  if [ "${total:-0}" -ge "$QUERY_LIMIT" ]; then
    echo "[span-export] WARNING: hit QUERY_LIMIT=${QUERY_LIMIT} this tick; the cursor advances so the remainder is picked up next tick, but consider a larger EXPORT_WINDOW/QUERY_LIMIT if this persists." >&2
  fi

  count=0
  skipped=0
  new_max="$last_max"
  n_at_new_max="$n_at_last_max"
  if [ -s /tmp/span-batch.tsv ]; then
    tab="$(printf '\t')"
    while IFS="$tab" read -r ns day line; do
      [ -n "$day" ] || continue
      # Boundary dedup: skip the entries at exactly last_max we already wrote.
      if [ "$ns" = "$last_max" ] && [ "$skipped" -lt "$n_at_last_max" ]; then
        skipped=$(( skipped + 1 ))
        continue
      fi
      dir="${ARCHIVE_DIR}/date=${day}"
      mkdir -p "$dir"
      printf '%s\n' "$line" >> "${dir}/spans.ndjson"
      count=$(( count + 1 ))
      # Track the new high-water ns and how many entries share it.
      if [ "$ns" -gt "$new_max" ]; then
        new_max="$ns"
        n_at_new_max=1
      elif [ "$ns" = "$new_max" ]; then
        n_at_new_max=$(( n_at_new_max + 1 ))
      fi
    done < /tmp/span-batch.tsv
  fi

  # Persist the cursor only when we actually wrote something new.
  if [ "$count" -gt 0 ]; then
    printf '%s %s' "$new_max" "$n_at_new_max" > "$STATE_FILE"
  fi

  echo "[span-export] appended ${count} span(s) (window ${EXPORT_WINDOW}, skipped ${skipped} boundary dup(s), cursor ts ${new_max})"
}

# One heartbeat per tick into Loki ({job="nas-archive", archive="spans"}),
# read by grafana/provisioning/alerting/nas-archive-freshness.yml: absent >= 1 h
# = exporter hung; newest_span_age_s > 36 h = alive but exporting nothing.
# With no state file yet the age is -1 (never "stale" under the > 129600 rule).
# Bounded curl and never fatal: a failed push logs one line and the loop goes on.
push_heartbeat() {
  tick_ok="$1"
  age=-1
  if [ -f "$STATE_FILE" ]; then
    cursor_ns="$(awk '{print $1}' "$STATE_FILE" 2>/dev/null || echo '')"
    case "$cursor_ns" in
      ''|*[!0-9]*) age=-1 ;;
      *) age=$(( $(date +%s) - cursor_ns / 1000000000 )) ;;
    esac
  fi
  line="nas_archive.heartbeat archive=spans newest_span_age_s=${age} tick_ok=${tick_ok}"
  body="$(printf '{"streams":[{"stream":{"job":"nas-archive","archive":"spans","host":"%s"},"values":[["%s000000000","%s"]]}]}' \
    "$HEARTBEAT_HOST" "$(date +%s)" "$line")"
  curl -s --connect-timeout 10 --max-time 20 -o /dev/null -f \
    -H 'Content-Type: application/json' -X POST \
    --data "$body" "${LOKI_URL}/loki/api/v1/push" 2>/dev/null \
    || echo "[span-export] heartbeat push to ${LOKI_URL} failed (continuing)" >&2
  return 0
}

echo "[span-export] starting: LOKI_URL=${LOKI_URL} interval=${EXPORT_INTERVAL_SECONDS}s window=${EXPORT_WINDOW} retention=${RETENTION_DAYS}d archive=${ARCHIVE_DIR}"
while true; do
  tick_ok=true
  export_once || { tick_ok=false; echo "[span-export] export tick failed (continuing)" >&2; }
  prune_old_partitions || true
  push_heartbeat "$tick_ok" || true
  touch "$LIVENESS_FILE" || true
  sleep "$EXPORT_INTERVAL_SECONDS"
done
