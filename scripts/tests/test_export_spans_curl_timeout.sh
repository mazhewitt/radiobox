#!/usr/bin/env bash
# Guard: the span exporter's Loki query must carry curl timeouts.
#
# Why: the exporter is a `while true` loop whose only network call is one
# `curl -sG` against Loki. On 2026-09-13 13:29 that call never returned (Loki
# stalled mid-response), and with no --max-time the loop hung for 18 days —
# container "Up", last log line from September, archive silently frozen while
# Loki kept every span. A bounded request fails the tick and the loop retries
# five minutes later, which is the behaviour the script already promises in
# its "(will retry next tick)" branch.
#
# The script is Alpine `sh` with GNU-date dependency checks, so it is not
# runnable on the laptop; this test reads the curl invocation instead.
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
script="$here/../../deploy/nas/loki-grafana/span-export/export-spans.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

# The curl call spans continuation lines; join them so the flags can be read
# as one command regardless of how the lines are wrapped.
call="$(awk '/curl -sG/{f=1} f{printf "%s ", $0} f && !/\\$/{exit}' "$script")"
[ -n "$call" ] && ok "found the Loki curl call" || bad "no 'curl -sG' call in $script"
grep -q -- '--connect-timeout [0-9]' <<<"$call" \
  && ok "curl has --connect-timeout" || bad "curl lacks --connect-timeout (a dead Loki would block the tick)"
grep -q -- '--max-time [0-9]' <<<"$call" \
  && ok "curl has --max-time" || bad "curl lacks --max-time (a stalled response hangs the exporter for good)"
max="$(grep -o -- '--max-time [0-9]*' <<<"$call" | awk '{print $2}')"
if [ -n "${max:-}" ] && [ "$max" -lt 300 ]; then
  ok "--max-time ($max s) is shorter than the 300 s tick interval"
else
  bad "--max-time must be shorter than EXPORT_INTERVAL_SECONDS (300) so a slow tick cannot pile up"
fi
printf '%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
