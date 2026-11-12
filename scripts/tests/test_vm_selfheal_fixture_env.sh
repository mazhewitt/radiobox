#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/02 unit 2: deploy/lib/vm_selfheal.sh
# heals a leaked fixture-mode wakeword.env only on the dev VM, loudly and
# logged; elsewhere it fails with the named cause. The guest is a temp dir;
# selfheal_run_root / selfheal_rerender_env are exported bash functions (no
# temp executables: macOS fresh-exec stall). Cannot prove the real Ansible
# re-render or /var/lib/radiobox perms on the VM: that is the human VM drill.
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
real_lib="$here/../../deploy/lib/vm_selfheal.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT
ORIG=$'RADIOBOX_WAKE_INPUT=alsa\n'
FIX=$'RADIOBOX_WAKE_INPUT=fixture\n'

# Guest paths are rewritten onto $G; commands logged.
# PROBE_FAIL=<n>:<rc> makes the n-th env probe fail transport-style (no
# output, rc e.g. 255 ssh / 124 timeout); RESTART_RC fails the restart.
selfheal_run_root() {
  local c="$1"; echo "root: $c" >> "$G/calls"
  c="${c//\/etc\/radiobox/$G/etc}"; c="${c//\/var\/lib\/radiobox/$G/var}"
  case "$c" in *systemctl*) return "${RESTART_RC:-0}";; esac
  case "$c" in *wakeprobe*)
    echo x >> "$G/probes"
    if [ -n "${PROBE_FAIL:-}" ] && [ "$(wc -l < "$G/probes" | tr -d ' ')" = "${PROBE_FAIL%%:*}" ]; then
      return "${PROBE_FAIL#*:}"
    fi;;
  esac
  bash -c "$c"
}
selfheal_rerender_env() {
  echo "rerender $1" >> "$G/calls"
  [ "${RERENDER:-ok}" = fail ] && return 2
  [ "${RERENDER:-ok}" = timeout ] && return 124
  [ "${RERENDER:-ok}" = noop ] && return 0
  printf '%s' "$ORIG" > "$G/etc/wakeword.env"
}
export -f selfheal_run_root selfheal_rerender_env; export ORIG

run() {  # run <lib> <host> ; START_ENV, RERENDER env
  G="$root/c$RANDOM$RANDOM"; mkdir -p "$G/etc" "$G/var"; : > "$G/calls"
  printf '%s' "${START_ENV:-$ORIG}" > "$G/etc/wakeword.env"
  G="$G" bash -c "source '$1'; heal_fixture_wakeword_env '$2'" > "$G/out" 2>&1
  RC=$?; OUT="$(cat "$G/out")"; CALLS="$(cat "$G/calls")"
}
logged() { [ -s "$G/var/fixture-env-heals.log" ] && grep -q '^20[0-9-]*T[0-9:]*Z ' "$G/var/fixture-env-heals.log"; }

suite() {
  local lib="$1"
  START_ENV="$FIX" run "$lib" radiobox-vm
  check "vm+fixture: exit 0" '[ "$RC" = 0 ]'
  check "vm+fixture: HEALED banner" 'grep -qF "⚠ HEALED: wakeword.env was left in fixture mode by an earlier run — re-rendered" <<<"$OUT"'
  check "vm+fixture: rerendered" 'grep -q "^rerender radiobox-vm" <<<"$CALLS"'
  check "vm+fixture: wakeword restarted" 'grep -q "systemctl restart radiobox-wakeword" <<<"$CALLS"'
  check "vm+fixture: heal logged" 'logged'
  START_ENV="$FIX" run "$lib" radiobox-pi
  check "pi+fixture: non-zero" '[ "$RC" != 0 ]'
  check "pi+fixture: named cause" 'grep -qF "✗ wakeword.env in fixture mode" <<<"$OUT"'
  check "pi+fixture: no rerender" '! grep -q rerender <<<"$CALLS"'
  check "pi+fixture: no restart" '! grep -q "systemctl restart" <<<"$CALLS"'
  check "pi+fixture: log untouched" '[ ! -e "$G/var/fixture-env-heals.log" ]'
  run "$lib" radiobox-vm
  check "not fixture: exit 0" '[ "$RC" = 0 ]'
  check "not fixture: no rerender/restart" '! grep -q "rerender\|systemctl" <<<"$CALLS"'
  check "not fixture: no HEALED, no log" '! grep -q HEALED <<<"$OUT" && [ ! -e "$G/var/fixture-env-heals.log" ]'
  START_ENV="$FIX" RERENDER=noop run "$lib" radiobox-vm
  check "rerender leaves fixture: non-zero" '[ "$RC" != 0 ]'
  check "rerender leaves fixture: named cause" 'grep -qF "still in fixture mode after re-render" <<<"$OUT"'
  check "rerender leaves fixture: no HEALED" '! grep -q HEALED <<<"$OUT"'
  START_ENV="$FIX" RERENDER=fail run "$lib" radiobox-vm
  check "rerender fails: non-zero" '[ "$RC" != 0 ]'
  check "rerender fails: named cause, no HEALED" 'grep -qF "env re-render failed" <<<"$OUT" && ! grep -q HEALED <<<"$OUT"'
  START_ENV="$FIX" RERENDER=timeout run "$lib" radiobox-vm
  check "rerender times out: non-zero, named timeout" '[ "$RC" != 0 ] && grep -qF "env re-render failed (timed out)" <<<"$OUT" && ! grep -q HEALED <<<"$OUT"'
  PROBE_FAIL=1:255 run "$lib" radiobox-vm
  check "pre-probe ssh fails: non-zero" '[ "$RC" != 0 ]'
  check "pre-probe ssh fails: named cause" 'grep -qF "could not read /etc/radiobox/wakeword.env on radiobox-vm: ssh failed" <<<"$OUT"'
  check "pre-probe ssh fails: no rerender, no HEALED" '! grep -q rerender <<<"$CALLS" && ! grep -q HEALED <<<"$OUT"'
  START_ENV="$FIX" PROBE_FAIL=2:255 run "$lib" radiobox-vm
  check "post-heal re-check ssh fails: non-zero, no HEALED" '[ "$RC" != 0 ] && ! grep -q HEALED <<<"$OUT"'
  check "post-heal re-check ssh fails: named cause, no log" 'grep -qF "could not read /etc/radiobox/wakeword.env" <<<"$OUT" && [ ! -e "$G/var/fixture-env-heals.log" ]'
  START_ENV="$FIX" PROBE_FAIL=1:124 run "$lib" radiobox-vm
  check "pre-probe times out: non-zero, named timeout" '[ "$RC" != 0 ] && grep -qF "timed out" <<<"$OUT"'
  rm -f "$G/etc/wakeword.env"; : > "$G/calls"
  G="$G" bash -c "source '$lib'; heal_fixture_wakeword_env radiobox-vm" > "$G/out" 2>&1; RC=$?; OUT="$(cat "$G/out")"
  check "missing env file: non-zero, named cause" '[ "$RC" != 0 ] && grep -qF "could not read /etc/radiobox/wakeword.env" <<<"$OUT"'
  START_ENV="$FIX" RESTART_RC=1 run "$lib" radiobox-vm
  check "restart fails: non-zero, named cause, no HEALED" '[ "$RC" != 0 ] && grep -qF "failed to restart" <<<"$OUT" && ! grep -q HEALED <<<"$OUT"'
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
mutant drop-host-gate 's/if ! is_dev_vm_host "\$host"; then/if false; then/'
mutant drop-recheck 's/_wakeword_env_probe "\$host"; rc=\$?  # post-heal re-check/rc=1/'
mutant probe-error-is-clean 's/^  return 2$/  return 1/'
mutant restart-failure-ignored 's/restart radiobox-wakeword.service"; rc=\$?/restart radiobox-wakeword.service"; rc=0/'

# The default guest steps carry a hard deadline (no stubs here).
bound_out="$(bash -c "source '$real_lib'; _selfheal_bounded 1 sleep 5; echo rc=\$?" 2>&1)"
if grep -q '^rc=124$' <<<"$bound_out"; then echo "PASS bounded wait kills a hung command (rc 124)"
else echo "FAIL bounded wait: $bound_out"; real_fail=$((real_fail+1)); fi
for pat in 'ConnectTimeout=' 'BatchMode=yes' '_selfheal_bounded "\$SELFHEAL_SSH_TIMEOUT_S"' '_selfheal_bounded "\$SELFHEAL_RERENDER_TIMEOUT_S"'; do
  if grep -q "$pat" "$real_lib"; then echo "PASS default steps bounded: $pat"
  else echo "FAIL default steps not bounded: $pat"; real_fail=$((real_fail+1)); fi
done

[ "$real_fail" = 0 ]
