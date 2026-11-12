#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/04 unit 1: deploy/lib/capture_mute.sh
# mutes the VM capture source (kitchen_mic, id resolved by name) for the e2e
# block, restores it on every exit path, and asserts the restore loudly.
# capture_run_root is an exported bash function (no temp executables: macOS
# fresh-exec stall) that keeps the mute state in a file and only answers for
# the id it was given. Cannot prove that PipeWire mute reaches the wakeword:
# that was the live pw-record proof on radiobox-vm (recorded in the issue).
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings (they read RC/OUT/local_body)
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
lib="$here/../../deploy/lib/capture_mute.sh"
test_all="$here/../../deploy/test-all.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }
root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT

status_text() {  # status_text <id> [sink-first]
  local sinks=' ├─ Sinks:
 │      51. kitchen_speaker                     [vol: 1.00]'
  local sources=" ├─ Sources:
 │  *   $1. kitchen_mic                         [vol: 1.00]"
  printf 'Audio\n ├─ Devices:\n │      40. kitchen_mic                     [alsa]\n'
  if [ "${2:-}" = sink-first ]; then printf '%s\n%s\n' "$sinks" "$sources"; else printf '%s\n%s\n' "$sources" "$sinks"; fi
  printf ' └─ Streams:\n        90. radiobox-wakeword\n             91. input_FL        < kitchen_mic:capture_FL\n'
}

# UNMUTE=broken / MUTE=broken: set-mute <id> 0|1 "succeeds" but changes
# nothing. $G/status_fail makes `wpctl status` itself fail.
capture_run_root() {
  local c="$1"; echo "$c" >> "$G/calls"
  case "$c" in
    "podman exec radiobox-pipewire wpctl status")
      [ -e "$G/status_fail" ] && { echo "Error: no such container" >&2; return 125; }
      cat "$G/status" ;;
    "podman exec radiobox-pipewire wpctl get-volume $(cat "$G/id")")
      if [ -e "$G/garbage" ]; then echo "Object not found"; return 0; fi
      if [ "$(cat "$G/muted")" = 1 ]; then echo "Volume: 1.00 [MUTED]"; else echo "Volume: 1.00"; fi ;;
    "podman exec radiobox-pipewire wpctl set-mute $(cat "$G/id") "[01])
      local v="${c##* }"
      [ "$v" = 0 ] && [ "${UNMUTE:-}" = broken ] && return 0
      [ "$v" = 1 ] && [ "${MUTE:-}" = broken ] && return 0
      echo "$v" > "$G/muted" ;;
    *) echo "Object not found" >&2; return 1 ;;
  esac
}
# The role task runs podman on the guest; route it through the same double.
podman() { capture_run_root "podman $*"; }
export -f podman
export -f capture_run_root

setup() {  # setup <id> [sink-first]
  G="$root/g$RANDOM$RANDOM"; mkdir -p "$G"; : > "$G/calls"; echo 0 > "$G/muted"
  echo "$1" > "$G/id"; status_text "$1" "${2:-}" > "$G/status"; export G
}
run() {  # run <script>
  bash -c "source '$lib'; $1" > "$G/out" 2>&1; RC=$?; OUT="$(cat "$G/out")"
}

setup 34
run 'capture_source_id'
check "id resolved by name" '[ "$OUT" = 34 ]'
setup 117 sink-first
run 'capture_source_id'
check "shuffled id + sink listed first: still the source id" '[ "$OUT" = 117 ]'

setup 34
run 'capture_mute'
check "mute: rc 0" '[ "$RC" = 0 ]'
check "mute: state muted" '[ "$(cat "$G/muted")" = 1 ]'
run 'CAPTURE_MUTE_ARMED=1; capture_unmute; capture_assert_unmuted'
check "unmute+assert: rc 0" '[ "$RC" = 0 ]'
check "unmute: state cleared" '[ "$(cat "$G/muted")" = 0 ]'

setup 34
run 'capture_unmute'
check "unmute without an armed mute touches nothing" '! grep -q set-mute "$G/calls"'

setup 34
UNMUTE=broken run 'capture_mute; capture_unmute; capture_assert_unmuted'
check "broken restore: assert rc non-zero" '[ "$RC" != 0 ]'
check "broken restore: loud ✗ VM capture left muted" 'grep -qF "✗ VM capture left muted" <<<"$OUT"'

setup 34
MUTE=broken run 'capture_mute'
check "mute that does not read back muted: rc non-zero" '[ "$RC" != 0 ]'
check "mute that does not read back muted: named" 'grep -qF "did not read back muted" <<<"$OUT"'

# A successful assert disarms: a later EXIT restore must not reach the guest.
setup 34
run 'capture_mute; capture_unmute; capture_assert_unmuted || exit 9; : > "$G/calls"; capture_restore_on_exit'
check "assert success disarms: EXIT restore makes no remote call" '[ "$RC" = 0 ] && [ ! -s "$G/calls" ]'
# Never armed (local-only run, or died before the mute): no guest contact.
setup 34
run 'capture_restore_on_exit'
check "unarmed EXIT restore makes no remote call" '[ "$RC" = 0 ] && [ ! -s "$G/calls" ]'

# The EXIT path, through deploy/test-all.sh's REAL on_exit: a mid-block
# failure (exit 3) still unmutes and keeps rc; a failed restore turns a green
# exit red; the resolver-tunnel cleanup still runs (one combined trap).
ON_EXIT_SRC="$(sed -n '/^on_exit()/,/^}/p' "$test_all")"; export ON_EXIT_SRC
trap_script='stop_vm_resolver_tunnel() { echo tunnel-stopped; }
eval "$ON_EXIT_SRC"; trap on_exit EXIT'
setup 34
run "$trap_script; capture_mute; exit 3"
check "mid-block exit 3: rc preserved" '[ "$RC" = 3 ]'
check "mid-block exit 3: unmuted on EXIT" '[ "$(cat "$G/muted")" = 0 ]'
check "mid-block exit: combined trap still stopped the tunnel" 'grep -q tunnel-stopped <<<"$OUT"'
setup 34
UNMUTE=broken run "$trap_script; capture_mute; exit 0"
check "EXIT with broken restore: run turns red" '[ "$RC" = 1 ]'
check "EXIT with broken restore: loud ✗" 'grep -qF "✗ VM capture left muted" <<<"$OUT"'

# Wiring in deploy/test-all.sh.
check "test-all sources capture_mute.sh" 'grep -qx "source \"\$REPO_ROOT/deploy/lib/capture_mute.sh\"" "$test_all"'
local_body="$(sed -n '/^run_local()/,/^}/p' "$test_all")"
check "test-all runs this test in test-local" 'grep -qx "    bash scripts/tests/test_capture_mute.sh" <<<"$local_body"'
check "test-all has a single EXIT trap, on_exit" '[ "$(grep -c "^trap .* EXIT" "$test_all")" = 1 ] && grep -qx "trap on_exit EXIT" "$test_all"'
ln_of() { grep -n "$1" "$test_all" | head -1 | cut -d: -f1; }
check "mute after verify.yml, before first e2e leg" '[ "$(ln_of "verify.yml -e")" -lt "$(ln_of "^  capture_mute")" ] && [ "$(ln_of "^  capture_mute")" -lt "$(ln_of "wakeword-fixture-e2e.sh")" ]'
check "unmute+assert after the last e2e leg" '[ "$(ln_of "episode-topic-e2e.sh\"$")" -lt "$(ln_of "^  capture_unmute$")" ] && [ "$(ln_of "^  capture_unmute$")" -lt "$(ln_of "^  capture_assert_unmuted")" ]'

# The deaf-guest guard: the verification role's state check (11-C), run as a
# script against the same double. Unreadable state is a named red, never pass.
role="$here/../../deploy/ansible/roles/verification/tasks/main.yml"
ROLE_CMD="$(awk '
  /^- name: Check kitchen_mic capture source is not muted$/ { t = 1; next }
  t && /^- name:/ { exit }
  t && /^    cmd: \|$/ { c = 1; next }
  t && c { if ($0 ~ /^      / || $0 == "") { sub(/^      /, ""); print } else exit }' "$role")"
export ROLE_CMD
run_role() { bash -c 'eval "$ROLE_CMD"' > "$G/out" 2>&1; RC=$?; OUT="$(cat "$G/out")"; }
check "role guard extracted" '[ -n "$ROLE_CMD" ]'
setup 52 sink-first; run_role
check "role guard: unmuted source passes" '[ "$RC" = 0 ]'
setup 52; echo 1 > "$G/muted"; run_role
check "role guard: muted source is a named failure" '[ "$RC" = 1 ] && grep -qF "✗ capture source muted" <<<"$OUT"'
setup 34; : > "$G/status_fail"; run_role
check "role guard: wpctl status failing is a named red" '[ "$RC" = 2 ] && grep -qF "✗ capture source mute unreadable" <<<"$OUT"'
setup 34; sed -i.bak 's/34\. kitchen_mic/34. other_mic/' "$G/status"; run_role
check "role guard: source not found is a named red" '[ "$RC" = 2 ] && grep -qF "✗ capture source mute unreadable" <<<"$OUT"'
setup 34; : > "$G/garbage"; run_role
check "role guard: unexpected get-volume output is a named red" '[ "$RC" = 2 ] && grep -qF "✗ capture source mute unreadable" <<<"$OUT"'
awk_prog() { awk '/awk -v n=/ { a = 1; next } a && /^ *}'"'"'\)"$/ { exit } a { sub(/^ */, ""); print }' "$1"; }
check "role and lib share one awk program" '[ -n "$(awk_prog "$lib")" ] && [ "$(awk_prog "$lib")" = "$(awk_prog "$role")" ]'

printf '%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
