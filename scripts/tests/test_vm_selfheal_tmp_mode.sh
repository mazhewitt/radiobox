#!/usr/bin/env bash
# Guard for .scratch/dev-vm-tmp-perms-regress-on-boot/01 unit 2:
# heal_vm_tmp_mode resets a non-1777 guest /tmp only on the dev VM, loudly and
# logged; a Pi host gets no guest command at all. The guest is a temp dir;
# selfheal_run_root / stat / chmod are exported bash functions (no temp
# executables: macOS fresh-exec stall) and never touch a real /tmp. Cannot
# prove the real Debian stat format, sudo over ssh, or /var/lib/radiobox
# perms: that is the human VM drill (chmod 755 /tmp; make test-vm).
# shellcheck disable=SC2016,SC2034,SC2329  # checks are eval-ed strings; stubs called indirectly
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
real_lib="$here/../../deploy/lib/vm_selfheal.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT

# Guest: $G/mode holds /tmp's mode; /var/lib/radiobox -> $G/var.
# PROBE_FAIL=<n>:<rc> fails the n-th stat probe transport-style;
# STAT=garbled answers rc 0 with junk; CHMOD=noop leaves the mode; CHMOD_RC
# fails the chmod; AUSEARCH=absent|hit|fail; STRICT=1 calls the heal from a
# `set -e -o pipefail` caller (deploy.sh's shell options).
stat() {
  [ "$*" = "-c %a %U:%G %y /tmp" ] || return 9
  [ "${STAT:-ok}" = garbled ] && { echo "stat: weird output"; return 0; }
  echo "$(cat "$G/mode") root:root 2026-11-11 08:29:00.000000000 +0000"
}
chmod() {
  echo "chmod $*" >> "$G/calls"
  [ "$*" = "1777 /tmp" ] || return 9
  [ "${CHMOD:-ok}" = noop ] || echo 1777 > "$G/mode"
}
ausearch() { [ "${AUSEARCH:-absent}" = fail ] && return 1; echo "type=SYSCALL exe=/usr/bin/chmod comm=chmod pid=42 key=tmpmode"; }
selfheal_run_root() {
  local c="$1"; echo "root: $c" >> "$G/calls"
  c="${c//\/var\/lib\/radiobox/$G/var}"
  case "$c" in *tmpprobe*)
    echo x >> "$G/probes"
    if [ -n "${PROBE_FAIL:-}" ] && [ "$(wc -l < "$G/probes" | tr -d ' ')" = "${PROBE_FAIL%%:*}" ]; then
      return "${PROBE_FAIL#*:}"
    fi;;
  esac
  case "$c" in "chmod 1777 /tmp") chmod 1777 /tmp; return "${CHMOD_RC:-$?}";; esac
  case "$c" in *ausearch*) [ "${AUSEARCH:-absent}" = absent ] && return 1;; esac
  bash -c "$c"
}
export -f stat chmod ausearch selfheal_run_root

run() {  # run <lib> <host> ; START_MODE env
  G="$root/c$RANDOM$RANDOM"; mkdir -p "$G/var"; : > "$G/calls"
  echo "${START_MODE:-1777}" > "$G/mode"
  if [ "${STRICT:-0}" = 1 ]; then
    G="$G" bash -c "set -e -o pipefail; source '$1'; heal_vm_tmp_mode '$2'; echo heal-returned" > "$G/out" 2>&1
  else
    G="$G" bash -c "source '$1'; heal_vm_tmp_mode '$2'" > "$G/out" 2>&1
  fi
  RC=$?; OUT="$(cat "$G/out")"; CALLS="$(cat "$G/calls")"
}
logged() { [ -s "$G/var/tmp-mode-heals.log" ] && grep -q '^20[0-9-]*T[0-9:]*Z VM /tmp was 755 root:root (changed 2026-11-11 08:29' "$G/var/tmp-mode-heals.log"; }

suite() {
  local lib="$1"
  run "$lib" radiobox-vm
  check "1777: exit 0" '[ "$RC" = 0 ]'
  check "1777: no chmod" '! grep -q "^chmod" <<<"$CALLS"'
  check "1777: no HEALED, no log" '! grep -q HEALED <<<"$OUT" && [ ! -e "$G/var/tmp-mode-heals.log" ]'
  START_MODE=755 run "$lib" radiobox-vm
  check "755: exit 0" '[ "$RC" = 0 ]'
  check "755: chmod issued" 'grep -q "^chmod 1777 /tmp" <<<"$CALLS"'
  check "755: HEALED banner with facts" 'grep -qF "⚠ HEALED: VM /tmp was 755 root:root (changed 2026-11-11 08:29:00.000000000 +0000) — reset to 1777" <<<"$OUT"'
  check "755: heal logged" 'logged'
  check "755: ausearch absent is quiet" '! grep -q "audit:" <<<"$OUT"'
  START_MODE=755 run "$lib" radiobox-pi
  check "pi: exit 0" '[ "$RC" = 0 ]'
  check "pi: no guest command at all" '[ -z "$CALLS" ]'
  START_MODE=755 PROBE_FAIL=1:255 run "$lib" radiobox-vm
  check "probe ssh fails: red, named cause, no heal" '[ "$RC" != 0 ] && grep -qF "could not stat /tmp on radiobox-vm: ssh failed" <<<"$OUT" && ! grep -q "^chmod" <<<"$CALLS" && ! grep -q HEALED <<<"$OUT"'
  START_MODE=755 PROBE_FAIL=1:124 run "$lib" radiobox-vm
  check "probe times out: red, named timeout" '[ "$RC" != 0 ] && grep -qF "timed out" <<<"$OUT"'
  START_MODE=755 STAT=garbled run "$lib" radiobox-vm
  check "probe answers junk: red, names the answer, no heal" '[ "$RC" != 0 ] && grep -qF "could not stat /tmp on radiobox-vm (stat: weird output" <<<"$OUT" && ! grep -q "^chmod" <<<"$CALLS" && ! grep -q HEALED <<<"$OUT"'
  START_MODE=755 CHMOD=noop run "$lib" radiobox-vm
  check "chmod leaves 755: red, no HEALED, no log" '[ "$RC" != 0 ] && grep -qF "still 755 after chmod 1777" <<<"$OUT" && ! grep -q HEALED <<<"$OUT" && [ ! -e "$G/var/tmp-mode-heals.log" ]'
  START_MODE=755 CHMOD_RC=255 run "$lib" radiobox-vm
  check "chmod ssh fails: red, named cause" '[ "$RC" != 0 ] && grep -qF "chmod 1777 failed (ssh failed" <<<"$OUT" && ! grep -q HEALED <<<"$OUT"'
  START_MODE=755 PROBE_FAIL=2:255 run "$lib" radiobox-vm
  check "re-check fails: red, no HEALED" '[ "$RC" != 0 ] && ! grep -q HEALED <<<"$OUT"'
  START_MODE=755 AUSEARCH=hit run "$lib" radiobox-vm
  check "ausearch hit printed after HEALED" '[ "$RC" = 0 ] && grep -q "audit: .*exe=/usr/bin/chmod" <<<"$OUT"'
  START_MODE=755 AUSEARCH=fail run "$lib" radiobox-vm
  check "ausearch failure does not red" '[ "$RC" = 0 ] && grep -q HEALED <<<"$OUT"'
  START_MODE=755 AUSEARCH=fail STRICT=1 run "$lib" radiobox-vm
  check "ausearch failure under set -e/pipefail caller: heal still returns" '[ "$RC" = 0 ] && grep -q HEALED <<<"$OUT" && grep -qx heal-returned <<<"$OUT"'
  START_MODE=755 STRICT=1 run "$lib" radiobox-vm
  check "ausearch absent under set -e/pipefail caller: heal still returns" '[ "$RC" = 0 ] && grep -qx heal-returned <<<"$OUT"'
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
mutant drop-mode-comparison 's/^  \[ "\$mode" = 1777 \] && return 0$/  :/'
mutant drop-host-gate 's/^  is_dev_vm_host "\$host" || return 0$/  :/'
mutant drop-recheck 's/after="\$(_tmp_mode_probe "\$host")" || return 1  # post-heal re-check/after=1777/'
mutant drop-malformed-answer-message '/^_tmp_mode_probe()/,/^}/s/^  if \[ "\$rc" = 0 \]; then$/  if false; then/'
mutant drop-audit-tolerance "s/| sed 's\/^\/  audit: \/' || true$/| sed 's\/^\/  audit: \/'/"
mutant drop-probe-error-handling 's/facts="\$(_tmp_mode_probe "\$host")" || return 1/facts="$(_tmp_mode_probe "$host")"/'

# deploy.sh's heal transport must not depend on known_hosts (a rebuilt VM or
# an unknown VM_HOST IP would otherwise die before Ansible runs; Ansible itself
# runs with host_key_checking = False). Run its selfheal_run_root with ssh and
# the deadline wrapper stubbed and read the argv it would send.
deploy_sh="$here/../../deploy/fusion/deploy.sh"
transport="$(sed -n '/^selfheal_run_root() {$/,/^}$/p' "$deploy_sh")"
argv="$(
  _selfheal_bounded() { shift; "$@"; }
  ssh() { printf '%s\n' "$@"; }
  SELFHEAL_SSH_TIMEOUT_S=60 port=2222 user=dev host=10.0.0.9
  eval "$transport"
  selfheal_run_root "stat /tmp"
)"
check "deploy.sh defines its own heal transport" '[ -n "$transport" ]'
check "deploy.sh heal ssh skips host-key checking" 'grep -qx StrictHostKeyChecking=no <<<"$argv" && grep -qx UserKnownHostsFile=/dev/null <<<"$argv"'
check "deploy.sh heal ssh is bounded + batch, targets user@host:port" 'grep -qx BatchMode=yes <<<"$argv" && grep -qx ConnectTimeout=10 <<<"$argv" && grep -qx dev@10.0.0.9 <<<"$argv" && grep -qx 2222 <<<"$argv"'
check "deploy.sh transport defined before the heal call" '[ "$(grep -n "^selfheal_run_root() {" "$deploy_sh" | cut -d: -f1)" -lt "$(grep -n "heal_vm_tmp_mode \"\$limit\"" "$deploy_sh" | cut -d: -f1)" ]'
[ "$fail" = 0 ] || real_fail=$((real_fail+fail))

[ "$real_fail" = 0 ]
