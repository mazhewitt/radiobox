#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/03 unit 2: heal_pipewire_engine_stall
# (deploy/lib/vm_selfheal.sh) runs the unit-1 silent pw-play probe from
# deploy/lib/pipewire_stall.sh over selfheal_run_root. Stall on the dev VM ->
# capture diagnostics, restart pipewire/piper/resolver/wakeword in order,
# re-probe once, HEALED + heal log; still stalled -> red; non-VM -> named red,
# no restart; healthy -> no-op. Both real libs are sourced; only
# selfheal_run_root is stubbed (exported bash function, no temp executables:
# macOS fresh-exec stall). It answers the probe from PROBE_SEQ (comma list,
# one per call; "none" = transport failure rc 255). Cannot prove real systemd
# restart semantics or sudo over ssh: that is the human drill
# (podman pause radiobox-pipewire; make test-vm).
# shellcheck disable=SC2016,SC2034,SC2329  # checks are eval-ed strings; stubs called indirectly
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
real_lib="$here/../../deploy/lib/vm_selfheal.sh"
pw_lib="$here/../../deploy/lib/pipewire_stall.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT

# CAPTURE=fail: no diag= marker; RESTART_RC=<unit>:<rc>; LOG_RC: heal-log
# append fails.
selfheal_run_root() {
  local c="$1" n ans
  case "$c" in
    *"pwprobe rc="*)
      echo x >> "$G/probes"; n="$(wc -l < "$G/probes" | tr -d ' ')"
      ans="$(cut -d, -f"$n" <<<"$PROBE_SEQ")"
      echo "probe" >> "$G/calls"
      [ "$ans" = none ] && return 255
      echo "pwprobe rc=$ans"; return 0 ;;
    *heals.log*)
      echo "record" >> "$G/calls"
      [ -n "${LOG_RC:-}" ] && return "$LOG_RC"
      bash -c "${c//\/var\/lib\/radiobox/$G/var}" ;;
    *pipewire-stall-*)
      echo "capture" >> "$G/calls"
      [ "${CAPTURE:-ok}" = fail ] && return 1
      echo "diag=/var/lib/radiobox/diag/pipewire-stall-20261113T000000Z.txt"; return 0 ;;
    "systemctl restart "*)
      echo "${c#systemctl restart }" >> "$G/calls"
      [ "${RESTART_RC:-}" != "" ] && [ "${c#systemctl restart }" = "${RESTART_RC%%:*}.service" ] && return "${RESTART_RC#*:}"
      return 0 ;;
    *) echo "unexpected: $c" >> "$G/calls"; return 9 ;;
  esac
}
export -f selfheal_run_root

run() {  # run <lib> <host> ; PROBE_SEQ env
  G="$root/c$RANDOM$RANDOM"; mkdir -p "$G/var"; : > "$G/calls"; : > "$G/probes"
  if [ "${STRICT:-0}" = 1 ]; then
    G="$G" bash -c "set -e -o pipefail; source '$pw_lib'; source '$1'; heal_pipewire_engine_stall '$2'; echo heal-returned" > "$G/out" 2>&1
  else
    G="$G" bash -c "source '$pw_lib'; source '$1'; heal_pipewire_engine_stall '$2'" > "$G/out" 2>&1
  fi
  RC=$?; OUT="$(cat "$G/out")"; CALLS="$(tr '\n' ' ' < "$G/calls")"
}
restarts() { grep -c '\.service$' "$G/calls"; }
logged() { grep -q '^20[0-9-]*T[0-9:]*Z PipeWire engine stall on radiobox-vm' "$G/var/pipewire-stall-heals.log" 2>/dev/null; }
ORDER="probe capture radiobox-pipewire.service radiobox-piper.service radiobox-resolver.service radiobox-wakeword.service probe "
DIAG="/var/lib/radiobox/diag/pipewire-stall-20261113T000000Z.txt"

suite() {
  local lib="$1"
  PROBE_SEQ=0 run "$lib" radiobox-vm
  check "healthy: rc 0, one probe, nothing else" '[ "$RC" = 0 ] && [ "$CALLS" = "probe " ] && [ -z "$OUT" ]'
  PROBE_SEQ=124,0 run "$lib" radiobox-vm
  check "vm stall: rc 0" '[ "$RC" = 0 ]'
  check "vm stall: capture, ordered restarts, re-probe, record" '[ "$CALLS" = "${ORDER}record " ]'
  check "vm stall: HEALED banner with diag path" 'grep -qxF "⚠ HEALED: PipeWire engine stall — restarted (diagnostics: $DIAG)" <<<"$OUT"'
  check "vm stall: heal logged with timestamp" 'logged'
  PROBE_SEQ=137,0 run "$lib" radiobox-vm
  check "vm stall 137: healed" '[ "$RC" = 0 ] && grep -q HEALED <<<"$OUT" && [ "$(restarts)" = 4 ]'
  PROBE_SEQ=124,124 run "$lib" radiobox-vm
  check "vm stall twice: red, named, probed twice, no HEALED, no log" '[ "$RC" = 1 ] && grep -qF "still stalls after restart" <<<"$OUT" && [ "$(grep -c ^probe "$G/calls")" = 2 ] && ! grep -q HEALED <<<"$OUT" && [ ! -e "$G/var/pipewire-stall-heals.log" ]'
  PROBE_SEQ=124,0 run "$lib" radiobox-pi
  check "pi stall: red, named, diag, zero restarts" '[ "$RC" = 1 ] && grep -qF "PipeWire engine stall (environment, not code) on radiobox-pi — diagnostics: $DIAG" <<<"$OUT" && [ "$(restarts)" = 0 ] && [ "$CALLS" = "probe capture " ]'
  PROBE_SEQ=0 run "$lib" radiobox-pi
  check "pi healthy: no-op" '[ "$RC" = 0 ] && [ "$CALLS" = "probe " ]'
  PROBE_SEQ=none run "$lib" radiobox-vm
  check "no result: red, transport named, no restart" '[ "$RC" = 1 ] && grep -qF "got no result (transport failure)" <<<"$OUT" && [ "$CALLS" = "probe " ]'
  PROBE_SEQ=3 run "$lib" radiobox-vm
  check "other rc: red, named, no restart" '[ "$RC" = 1 ] && grep -qF "failed (rc=3)" <<<"$OUT" && [ "$CALLS" = "probe " ]'
  PROBE_SEQ=124,none run "$lib" radiobox-vm
  check "re-probe no result: red, no HEALED" '[ "$RC" = 1 ] && grep -qF "re-probe after restart got no result" <<<"$OUT" && ! grep -q HEALED <<<"$OUT"'
  PROBE_SEQ=124,0 RESTART_RC=radiobox-piper:255 run "$lib" radiobox-vm
  check "restart fails: red, named cause, stops there" '[ "$RC" = 1 ] && grep -qF "radiobox-piper.service failed to restart (ssh failed (rc 255))" <<<"$OUT" && ! grep -q HEALED <<<"$OUT" && [ "$(restarts)" = 2 ]'
  PROBE_SEQ=124,0 CAPTURE=fail run "$lib" radiobox-vm
  check "capture fails: still heals, banner says capture failed" '[ "$RC" = 0 ] && grep -qxF "⚠ HEALED: PipeWire engine stall — restarted (diagnostics: capture failed)" <<<"$OUT"'
  PROBE_SEQ=124,0 LOG_RC=1 run "$lib" radiobox-vm
  check "log append fails: still healed, warns" '[ "$RC" = 0 ] && grep -q HEALED <<<"$OUT" && grep -qF "could not append to /var/lib/radiobox/pipewire-stall-heals.log" <<<"$OUT"'
  PROBE_SEQ=124,0 STRICT=1 run "$lib" radiobox-vm
  check "set -e/pipefail caller: heal returns" '[ "$RC" = 0 ] && grep -qx heal-returned <<<"$OUT"'
  PROBE_SEQ=124,124 STRICT=1 run "$lib" radiobox-vm
  check "set -e/pipefail caller, still stalled: red with cause" '[ "$RC" != 0 ] && grep -qF "still stalls after restart" <<<"$OUT"'
}

suite "$real_lib"
echo "-- $pass passed, $fail failed (real helper)"
real_fail=$fail

mutant() {  # $1 name, $2 sed expression: each mutant must red a check
  local m="$root/mutant-$1.sh" before=$fail
  sed "$2" "$real_lib" > "$m"
  cmp -s "$m" "$real_lib" && { echo "MUTANT $1: sed did not apply"; real_fail=$((real_fail+1)); return; }
  suite "$m" >/dev/null
  if [ "$fail" -gt "$before" ]; then echo "MUTANT $1 killed"; else echo "MUTANT $1 SURVIVED"; real_fail=$((real_fail+1)); fi
  fail=$before
}
mutant drop-host-gate '/^heal_pipewire_engine_stall()/,/^}/s/if ! is_dev_vm_host "\$host"; then/if false; then/'
mutant restart-order 's/for unit in radiobox-pipewire radiobox-piper /for unit in radiobox-piper radiobox-pipewire /'
mutant drop-a-restart 's/radiobox-resolver radiobox-wakeword; do/radiobox-resolver; do/'
mutant restart-failure-ignored 's/^    if \[ "\$rc" != 0 \]; then$/    if false; then/'
mutant drop-reprobe 's/^  if ! pipewire_silent_play_rc; then  # post-heal re-probe$/  if false; then/'
mutant capture-after-restart '/^heal_pipewire_engine_stall()/,/^}/{/pipewire_stall_capture; then diag/d;}; s/^  if ! pipewire_silent_play_rc; then  # post-heal re-probe$/  pipewire_stall_capture; diag="$PIPEWIRE_DIAG_PATH"\n&/'
mutant drop-137 's/^    124|137) ;;$/    124) ;;/'
mutant no-result-is-healthy '/^heal_pipewire_engine_stall()/,/^}/s/got no result (transport failure) — engine state unknown" >&2$/&; return 0/'
mutant drop-record 's/^  selfheal_record pipewire-stall /  true /'
mutant drop-runner-binding 's/^  local PIPEWIRE_RUN_ROOT=selfheal_run_root$/  local PIPEWIRE_RUN_ROOT=run_remote_root/'

# test-all.sh wiring: sources the probe lib and calls the heal before verify.yml.
ta="$here/../../deploy/test-all.sh"
heal_line="$(grep -n 'heal_pipewire_engine_stall radiobox-vm' "$ta" | head -1 | cut -d: -f1)"
verify_line="$(grep -n 'ansible-playbook verify.yml' "$ta" | head -1 | cut -d: -f1)"
check "test-all.sh sources pipewire_stall.sh" 'grep -q "^source \"\$REPO_ROOT/deploy/lib/pipewire_stall.sh\"" "$ta"'
check "test-all.sh heals the stall before verify.yml" '[ -n "$heal_line" ] && [ "$heal_line" -lt "$verify_line" ]'
check "test-all.sh registers this test" 'grep -q "bash scripts/tests/test_vm_selfheal_pipewire_stall.sh" "$ta"'
[ "$fail" = 0 ] || real_fail=$((real_fail+fail))

[ "$real_fail" = 0 ]
