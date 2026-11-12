#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/02 unit 1: the shared wakeword.env
# fixture swap (deploy/lib/wakeword_env.sh) restores on every exit path,
# refuses to stack on a leaked fixture env, and goes red when it cannot
# restore. Temp dirs stand in for /etc/radiobox and /var/lib/radiobox;
# systemctl is an exported bash function (no temp executables: macOS
# fresh-exec stall).
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
real_lib="$here/../../deploy/lib/wakeword_env.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

if [ "$(id -u)" = 0 ]; then
  echo "skip: run as non-root (chmod 000 does not block root)"; exit 0
fi

root="$(mktemp -d)"; trap 'chmod -R u+rwx "$root" 2>/dev/null; rm -rf "$root"' EXIT
systemctl() { echo "$*" >> "$SYSTEMCTL_LOG"; }; export -f systemctl
ORIG=$'RADIOBOX_WAKE_INPUT=alsa\nRADIOBOX_WAKE_ENABLED=true\n'
FIX=$'RADIOBOX_WAKE_INPUT=fixture\nRADIOBOX_WAKE_FIXTURE_PATH=/x.wav\n'

is_orig() { cmp -s "$CASE/etc/wakeword.env" <(printf '%s' "$ORIG"); }

# run <lib> <script>: fresh dirs, runs script in a real bash with the lib sourced.
run() {
  local d="$root/case$RANDOM$RANDOM"; mkdir -p "$d/etc" "$d/var"
  printf '%s' "${START_ENV:-$ORIG}" > "$d/etc/wakeword.env"
  CASE="$d"; : > "$d/systemctl.log"
  WAKE_ENV_DIR="$d/etc" WAKE_BAK_DIR="$d/var/lib" SYSTEMCTL_LOG="$d/systemctl.log" \
    FIX="$FIX" bash -c "source '$1'; $2" > "$d/out" 2>&1
  RC=$?; OUT="$(cat "$d/out")"
}

suite() {  # $1 = lib under test; prints nothing, records results
  local lib="$1"
  # 1 happy path
  run "$lib" 'body() { grep -q "^RADIOBOX_WAKE_INPUT=fixture" "$WAKE_ENV_DIR/wakeword.env" && touch "$WAKE_ENV_DIR/ran"; }
    printf "%s" "$FIX" | with_fixture_wakeword_env e2e body'
  check "happy: exit 0" '[ "$RC" = 0 ]'
  check "happy: command saw fixture env" '[ -f "$CASE/etc/ran" ]'
  check "happy: env restored byte-for-byte" 'is_orig'
  check "happy: bak removed" '[ ! -e "$CASE/var/lib/wakeword.env.e2e.bak" ]'
  check "happy: reset-failed then restart" '[ "$(cat "$CASE/systemctl.log")" = "$(printf "reset-failed radiobox-wakeword.service\nrestart radiobox-wakeword.service")" ]'
  # 1b command failure still restores, keeps the command's rc
  run "$lib" 'body() { return 7; }; printf "%s" "$FIX" | with_fixture_wakeword_env e2e body'
  check "failing command: rc propagated" '[ "$RC" = 7 ]'
  check "failing command: env restored" 'is_orig'
  # 2 refuse
  START_ENV="$FIX" run "$lib" 'body() { touch "$WAKE_ENV_DIR/ran"; }; printf "%s" "$FIX" | with_fixture_wakeword_env e2e body'
  check "refuse: non-zero" '[ "$RC" != 0 ]'
  check "refuse: named message" 'grep -qF "✗ wakeword.env is in fixture mode (leaked from an earlier run) — run make deploy-vm" <<<"$OUT"'
  check "refuse: no bak" '[ ! -e "$CASE/var/lib/wakeword.env.e2e.bak" ]'
  check "refuse: command not run" '[ ! -e "$CASE/etc/ran" ]'
  # 3 restore failure
  run "$lib" 'body() { chmod 000 "$WAKE_BAK_DIR/wakeword.env.e2e.bak"; }; printf "%s" "$FIX" | with_fixture_wakeword_env e2e body'
  check "restore failure: non-zero" '[ "$RC" != 0 ]'
  check "restore failure: loud ✗" 'grep -q "✗ cannot restore" <<<"$OUT"'
  # 4 nested: inner refuses, outer original survives
  run "$lib" 'inner() { :; }; outer() { printf "%s" "$FIX" | with_fixture_wakeword_env inner-site inner; }
    printf "%s" "$FIX" | with_fixture_wakeword_env outer-site outer'
  check "nested: inner refused" 'grep -q "leaked from an earlier run" <<<"$OUT"'
  check "nested: outer original survives" 'is_orig'
  check "nested: inner bak never created" '[ ! -e "$CASE/var/lib/wakeword.env.inner-site.bak" ]'
  # 5 post-restore assert: bak itself is fixture-mode (snapshot taken of a leak)
  run "$lib" 'body() { printf "%s" "$FIX" > "$WAKE_BAK_DIR/wakeword.env.e2e.bak"; }; printf "%s" "$FIX" | with_fixture_wakeword_env e2e body'
  check "post-restore assert: non-zero" '[ "$RC" != 0 ]'
  check "post-restore assert: loud ✗" 'grep -q "✗ wakeword.env is still in fixture mode" <<<"$OUT"'
}

suite "$real_lib"
echo "-- $pass passed, $fail failed (real helper)"
real_fail=$fail

# Mutation checks: each mutant must red at least one check.
mutant() {  # $1 name, $2 sed expression
  local m="$root/mutant-$1.sh" before=$fail
  sed "$2" "$real_lib" > "$m"
  if cmp -s "$m" "$real_lib"; then bad "mutation $1: sed did not change the helper"; return; fi
  pass=0; fail=0; suite "$m" >/dev/null
  local mf=$fail; pass=0; fail=$before
  if [ "$mf" -gt 0 ]; then ok "mutation $1 is caught ($mf checks red)"; else bad "mutation $1 survived"; fi
}
fail=$real_fail
mutant drop-refuse '/leaked from an earlier run/{n;s/return 1/:/;}'
mutant drop-post-assert '/still in fixture mode after restore/{n;s/ok=0/:/;}'

echo "== wakeword fixture env swap: $fail failed"
[ "$fail" = 0 ]
