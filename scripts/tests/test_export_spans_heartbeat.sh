#!/usr/bin/env bash
# Guard: the span exporter heartbeats into Loki and touches a liveness file on
# every loop tick, and compose healthchecks that file
# (.scratch/nas-archive-freshness-alert/01). A hung exporter (2026-09-13: 18
# days "Up", archive frozen) then stops heartbeating -> Grafana rule
# nas-span-export-heartbeat-absent-1h fires and `docker ps` shows unhealthy.
#
# Alpine sh + GNU date: not runnable on the laptop, so this reads the text.
# Missing-state-file choice: the heartbeat reports newest_span_age_s=-1, which
# the `> 129600` stale rule treats as not stale.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
dir="$here/../../deploy/nas/loki-grafana"
script="$dir/span-export/export-spans.sh"
compose="$dir/compose.yml"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

# Every curl (joined across continuation lines) must be time-bounded, <= 30 s
# for anything but the main query (which test_export_spans_curl_timeout pins).
calls="$(awk '/curl -s/{f=1} f{printf "%s ", $0} f && !/\\$/{print ""; f=0}' "$script")"
n=0
while IFS= read -r c; do
  [ -n "$c" ] || continue; n=$((n+1))
  grep -q -- '--connect-timeout [0-9]' <<<"$c" && grep -q -- '--max-time [0-9]' <<<"$c" \
    && ok "curl #$n has both timeouts" || bad "curl #$n lacks a timeout: $c"
done <<<"$calls"

push="$(grep '/loki/api/v1/push' <<<"$calls" || true)"
check "a heartbeat push to /loki/api/v1/push exists" '[ -n "$push" ]'
pmax="$(grep -o -- '--max-time [0-9]*' <<<"$push" | awk '{print $2}' | head -1)"
check "push --max-time <= 30 s" '[ -n "${pmax:-}" ] && [ "$pmax" -le 30 ]'
pct="$(grep -o -- '--connect-timeout [0-9]*' <<<"$push" | awk '{print $2}' | head -1)"
check "push --connect-timeout <= 30 s" '[ -n "${pct:-}" ] && [ "$pct" -le 30 ]'

check "labels job=nas-archive" 'grep -q "\"job\":\"nas-archive\"" "$script"'
check "labels archive=spans" 'grep -q "\"archive\":\"spans\"" "$script"'
check "line is nas_archive.heartbeat logfmt" 'grep -q "nas_archive.heartbeat archive=spans newest_span_age_s=" "$script"'
# tick_ok is checked by RUNNING the real functions + loop body once, with curl
# stubbed: a grep for "tick_ok=" is inert (push_heartbeat's own tick_ok="$1"
# matches). Functions = text from window_to_ns() up to the "starting" echo;
# body = the lines between `while true; do` and `done`; sleep is a no-op.
funcs="$(awk '/^window_to_ns\(\)/{f=1} /^echo "\[span-export\] starting/{f=0} f{print}' "$script")"
body="$(awk '/^while true; do/{f=1;next} f && /^done/{exit} f{print}' "$script")"
run_tick() {  # $1 = what the stubbed Loki query returns; prints the pushed heartbeat line
  local tmp; tmp="$(mktemp -d)"
  QUERY_RESP="$1" ARCHIVE_DIR="$tmp/spans" STATE_FILE="$tmp/spans/.export-state" \
  LIVENESS_FILE="$tmp/alive" HB_OUT="$tmp/hb" LOKI_URL=http://stub \
  EXPORT_WINDOW=10m QUERY_LIMIT=5000 RETENTION_DAYS=90 EXPORT_INTERVAL_SECONDS=0 \
  HEARTBEAT_HOST=test SPAN_SELECTOR='{job="x"}' FUNCS="$funcs" BODY="$body" sh -c '
    set -eu; mkdir -p "$ARCHIVE_DIR"
    curl() {
      case "$*" in
        */loki/api/v1/push*) while [ $# -gt 0 ]; do
            [ "$1" = --data ] && printf "%s" "$2" > "$HB_OUT"; shift; done ;;
        *) printf "%s" "$QUERY_RESP" ;;
      esac
    }
    sleep() { :; }
    eval "$FUNCS"; eval "$BODY"
  ' >/dev/null 2>&1
  jq -r '.streams[0].values[0][1]' "$tmp/hb" 2>/dev/null
  rm -rf "$tmp"
}
hb_fail_empty="$(run_tick '')"
hb_fail_status="$(run_tick '{"status":"error"}')"
hb_ok="$(run_tick '{"status":"success","data":{"result":[]}}')"
check "no Loki response -> heartbeat tick_ok=false ($hb_fail_empty)" 'grep -q " tick_ok=false" <<<"$hb_fail_empty"'
check "Loki error status -> heartbeat tick_ok=false ($hb_fail_status)" 'grep -q " tick_ok=false" <<<"$hb_fail_status"'
check "successful tick -> heartbeat tick_ok=true ($hb_ok)" 'grep -q " tick_ok=true" <<<"$hb_ok"'
check "no state file -> heartbeat newest_span_age_s=-1 ($hb_ok)" 'grep -q "newest_span_age_s=-1 " <<<"$hb_ok"'
check "missing state file -> newest_span_age_s=-1" 'grep -Eq "age=-1|age_s=-1" "$script"'

# The loop body: from `while true; do` to its `done`.
loop="$(awk '/^while true; do/{f=1} f{print} f && /^done/{exit}' "$script")"
check "found the while-true loop" '[ -n "$loop" ]'
hb_line="$(grep -n 'heartbeat' <<<"$loop" | head -1 | cut -d: -f1)"
touch_line="$(grep -n 'touch "\$LIVENESS_FILE"' <<<"$loop" | head -1 | cut -d: -f1)"
sleep_line="$(grep -n 'sleep ' <<<"$loop" | head -1 | cut -d: -f1)"
check "heartbeat is called in the loop before sleep" '[ -n "$hb_line" ] && [ -n "$sleep_line" ] && [ "$hb_line" -lt "$sleep_line" ]'
check "liveness touch is in the loop before sleep" '[ -n "$touch_line" ] && [ -n "$sleep_line" ] && [ "$touch_line" -lt "$sleep_line" ]'
check "heartbeat call cannot abort the loop (|| guard)" 'grep -q "push_heartbeat.*||" <<<"$loop"'

fn="$(awk '/^push_heartbeat\(\)/{f=1} f{print} f && /^}/{exit}' "$script")"
check "push_heartbeat function defined" '[ -n "$fn" ]'
check "a failed push cannot exit" '! grep -qw exit <<<"$fn"'

live="$(grep -o 'LIVENESS_FILE="[^"]*"' "$script" | sed 's/.*:-\([^}]*\)}.*/\1/' | head -1)"
check "liveness path defined" '[ -n "$live" ]'
svc="$(awk '/^  loki-span-export:/{f=1;next} f && /^  [a-z]/{exit} f{print}' "$compose")"
check "loki-span-export has a healthcheck" 'grep -q "healthcheck:" <<<"$svc"'
check "healthcheck references the liveness file $live" '[ -n "$live" ] && grep -qF "$live" <<<"$svc"'
check "healthcheck tolerates 15 min (3 ticks)" 'grep -q "mmin -15" <<<"$svc"'

# The script is baked into the image: a routine deploy-loki-grafana.sh run
# (rsync + Grafana restart) loads the new rules but keeps the OLD exporter, so
# the heartbeat rule fires and `docker restart` cannot clear it. The README
# fire drill must rebuild the exporter image first.
readme="$dir/README.md"
fsec="$(awk '/^## Archive freshness alerts/{f=1;next} f && /^## /{exit} f{print}' "$readme")"
check "README freshness section tells the operator to rebuild loki-span-export" 'grep -q "up -d --build loki-span-export" <<<"$fsec"'
rules="$dir/grafana/provisioning/alerting/nas-archive-freshness.yml"
check "heartbeat runbook says a restart is not enough, rebuild the image" 'grep -qi "rebuild" "$rules"'

printf '%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
