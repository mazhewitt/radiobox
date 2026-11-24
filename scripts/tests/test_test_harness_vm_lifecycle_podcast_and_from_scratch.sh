#!/usr/bin/env bash
# test-harness capability: drives the REAL deploy/test-all.sh (copied fresh
# into a temp tree per run) and the REAL Makefile recipe, with every
# effectful command stubbed as an exported bash function that appends to an
# event log (no temp executables: macOS fresh-exec stall). Proves:
#  - across a green, a failing and an interrupted run, the harness never
#    calls a VM lifecycle tool (vmrun, utmctl, limactl, ...) and no file it
#    sources or runs names one in command position;
#  - the VM stage executes deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh
#    against the target, and its result is the stage's pass/fail;
#  - `make test-from-scratch-deployment` runs deploy-vm, then test-all, and
#    exits non-zero without test-all when deploy-vm fails (or when test-all
#    fails).
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings
# spec: test-harness/utm-is-not-mutated-by-harness-lifecycle
# spec: test-harness/utm-stage-runs-podcast-fixture-e2e
# spec: test-harness/from-scratch-target-deploys-then-runs-the-full-suite
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

LIFECYCLE_TOOLS='vmrun|utmctl|limactl|prlctl|VBoxManage|virsh|multipass|qm'

build_tree() {
  rm -rf "$work/root"
  local r="$work/root"
  mkdir -p "$r/deploy/lib" "$r/deploy/ansible" "$r/deploy/satellite/tests" \
    "$r/resolver" "$r/tts" "$r/satellite" "$r/airplay" "$r/tools/turn_audit"
  cp "$repo/deploy/test-all.sh" "$r/deploy/test-all.sh"
  cp "$repo/deploy/lib/wakeword_env.sh" "$r/deploy/lib/wakeword_env.sh"
  { cat "$repo/deploy/lib/remote.sh"
    echo 'require_guest_answers() { ev "VM require_guest_answers $*"; }'
  } > "$r/deploy/lib/remote.sh"
  cat > "$r/deploy/lib/vm_selfheal.sh" <<'EOF'
heal_vm_tmp_mode() { ev "VM heal_tmp"; }
heal_fixture_wakeword_env() { ev "VM heal_env"; }
EOF
  echo 'heal_pipewire_engine_stall() { ev "VM heal_pw"; }' > "$r/deploy/lib/pipewire_stall.sh"
  cat > "$r/deploy/lib/capture_mute.sh" <<'EOF'
capture_mute() { ev "VM capture_mute"; }
capture_unmute() { ev "VM capture_unmute"; }
capture_assert_unmuted() { :; }
capture_restore_on_exit() { :; }
EOF
  echo 'run_corpus_replay() { ev "CORPUS"; }' > "$r/deploy/lib/corpus_replay.sh"
}

ev() { printf '%s\n' "$*" >> "$EVLOG"; }
cargo() { ev "LOCAL cargo $*"; }
npm() { ev "LOCAL npm $*"; }
uv() { ev "LOCAL uv $*"; }
python3() { ev "LOCAL python3 $*"; }
make() { ev "MAKE $*"; }
ssh() { ev "VM ssh $*"; }
scp() { ev "VM scp $*"; }
curl() { ev "NET curl $*"; }
ansible-playbook() { ev "VM ansible-playbook $*"; }
npx() { ev "VM npx $*"; }
# Every VM lifecycle tool is a stub that records the call.
vmrun() { ev "LIFECYCLE vmrun $*"; }
utmctl() { ev "LIFECYCLE utmctl $*"; }
limactl() { ev "LIFECYCLE limactl $*"; }
prlctl() { ev "LIFECYCLE prlctl $*"; }
VBoxManage() { ev "LIFECYCLE VBoxManage $*"; }
virsh() { ev "LIFECYCLE virsh $*"; }
multipass() { ev "LIFECYCLE multipass $*"; }
# `bash X` for a satellite e2e script: logged with its target env; fails when
# named in STUB_FAIL_SCRIPT; sends the harness SIGINT when named in
# STUB_INT_SCRIPT (an interrupted run).
bash() {
  case "$1" in
    */deploy/satellite/tests/*)
      local name; name="$(basename "$1")"
      ev "VM e2e $name provider=${VM_PROVIDER:-} host=${VM_HOST:-} user=${VM_USER:-}"
      if [ "$name" = "${STUB_INT_SCRIPT:-}" ]; then kill -INT "$HARNESS_PID"; return 0; fi
      [ "$name" != "${STUB_FAIL_SCRIPT:-}" ] ;;
    *) ev "LOCAL bash $*" ;;
  esac
}
export -f ev cargo npm uv python3 make ssh scp curl ansible-playbook npx bash \
  vmrun utmctl limactl prlctl VBoxManage virsh multipass
export REAL_BASH="$BASH"

run() {  # run MODE VAR=val ... ; sets RC, OUT, EV
  local mode="$1"; shift
  build_tree
  export EVLOG="$work/events.log"; : > "$EVLOG"
  # exec: the harness keeps this subshell's pid, which the INT stub targets.
  OUT="$(env -u VM_HOST -u VM_USER -u VM_PORT -u VM_PROVIDER -u SKIP_VM_E2E \
    -u STUB_FAIL_SCRIPT -u STUB_INT_SCRIPT "$@" \
    "$REAL_BASH" -c 'export HARNESS_PID=$$; exec "$REAL_BASH" "$0" "$1"' \
    "$work/root/deploy/test-all.sh" "$mode" 2>&1)"
  RC=$?
  EV="$(cat "$EVLOG")"
}
target='VM_HOST=guest.test VM_USER=tester'
no_lifecycle() { ! grep -q '^LIFECYCLE ' "$EVLOG"; }

# --- the VM is never managed by the harness lifecycle -----------------------
run all $target
check "all green: harness completes" '[ $RC = 0 ]'
check "all green: no VM lifecycle command" 'no_lifecycle'
run all $target STUB_FAIL_SCRIPT=play-stop-fixture-e2e.sh
check "all failing: harness fails" '[ $RC != 0 ]'
check "all failing: no VM lifecycle command (incl. exit trap)" 'no_lifecycle'
run vm $target STUB_INT_SCRIPT=wakeword-fixture-e2e.sh
check "vm interrupted: exits 130 before the next fixture" \
  '[ $RC = 130 ] && [[ $EV != *"wakeword-stop-fixture-e2e.sh"* ]]'
check "vm interrupted: no VM lifecycle command (incl. exit trap)" 'no_lifecycle'
check "harness, its libs and e2e scripts never call a VM lifecycle tool" \
  '! grep -qE "(^|[;&|(\`]|\\\$\(|\bthen|\bdo)[[:space:]]*($LIFECYCLE_TOOLS)([[:space:]]|$)" "$repo"/deploy/test-all.sh "$repo"/deploy/lib/*.sh "$repo"/deploy/satellite/tests/*.sh'

# --- the VM stage runs the podcast fixture and gates on it -----------------
run vm $target
check "vm: podcast fixture executed against the target, stage passed" \
  '[ $RC = 0 ] && [[ $EV == *"VM e2e play-stop-podcast-fixture-e2e.sh provider=ssh host=guest.test user=tester"* ]] && [[ $OUT == *"VM full audio/wake-word e2e stage passed"* ]]'
run vm $target STUB_FAIL_SCRIPT=play-stop-podcast-fixture-e2e.sh
check "vm: failing podcast fixture fails the stage" \
  '[ $RC != 0 ] && [[ $EV == *"VM e2e play-stop-podcast-fixture-e2e.sh"* ]] && [[ $OUT != *"stage passed"* ]] && [[ $EV != *"wake-false-wake-resume-e2e.sh"* ]]'

# --- make test-from-scratch-deployment: deploy-vm, then test-all -----------
# The real Makefile recipe with $(MAKE) pointed at a stub script run through
# bash (no fresh executable): it logs the target and fails on STUB_FAIL_TARGET.
cat > "$work/stubmake.sh" <<'EOF'
printf '%s\n' "$*" >> "$MKLOG"
[ "$1" != "${STUB_FAIL_TARGET:-}" ]
EOF
fs() {  # fs [STUB_FAIL_TARGET] ; sets RC, MK
  export MKLOG="$work/make.log"; : > "$MKLOG"
  (cd "$repo" && STUB_FAIL_TARGET="${1:-}" command make -s \
    MAKE="$REAL_BASH $work/stubmake.sh" test-from-scratch-deployment >/dev/null 2>&1)
  RC=$?
  MK="$(cat "$MKLOG")"
}
fs
check "from-scratch: deploy-vm then test-all, exit 0" \
  '[ $RC = 0 ] && [ "$MK" = "$(printf "deploy-vm\ntest-all")" ]'
fs deploy-vm
check "from-scratch: failed deploy-vm -> non-zero, test-all not run" \
  '[ $RC != 0 ] && [ "$MK" = "deploy-vm" ]'
fs test-all
check "from-scratch: failed test-all -> non-zero" \
  '[ $RC != 0 ] && [ "$MK" = "$(printf "deploy-vm\ntest-all")" ]'

echo "test-harness VM lifecycle + podcast fixture + from-scratch: $pass passed, $fail failed"
[ "$fail" = 0 ]
