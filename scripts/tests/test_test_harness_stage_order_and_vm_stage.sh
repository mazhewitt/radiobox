#!/usr/bin/env bash
# test-harness capability: drives the REAL deploy/test-all.sh (copied fresh
# into a temp tree per run, so an edit to it is seen here) with every
# effectful command stubbed as an exported bash function that appends to an
# event log (no temp executables: macOS fresh-exec stall). Proves:
#  - the local stage runs, and finishes, before the VM is contacted, and needs
#    no VM target or network command at all (`local` mode, VM_HOST unset);
#  - a missing VM_HOST / VM_USER or a guest that does not answer fails with an
#    actionable message, non-zero, and never reports the stage as passed;
#  - the VM stage reaches the target through deploy/lib/remote.sh, runs the
#    e2e scripts with the target env, and a failing e2e script fails the run;
#  - the live resolver leg sets RADIOBOX_LIVE_INTEGRATION=1 + RESOLVER_URL and
#    runs the integration file explicitly;
#  - the REAL podcast fixture script exits 0 with its WAVs absent and the
#    stage carries on to the next fixture;
#  - `make test-all` never invokes test-from-scratch-deployment, directly or
#    via a prerequisite (`make -n test-all`), nor does anything it calls.
# (The local suites themselves are stubbed here, so this does NOT prove what
# cargo/npm/pytest need at run time — only the harness's own ordering.)
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings
# spec: test-harness/from-scratch-target-is-not-invoked-by-make-test-all
# spec: test-harness/missing-utm-preconditions-fail-clearly
# spec: test-harness/podcast-fixture-skipped-when-wav-files-missing
# spec: test-harness/top-level-harness-opts-into-live-resolver-tests
# spec: test-harness/utm-full-e2e-uses-existing-target
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Fake repo root: the real harness, the real remote/wakeword libs (with the
# guest probe overridden), stub self-heal/capture/corpus libs, the real
# podcast fixture script + its lib, and NO sounds/ directory.
build_tree() {
  rm -rf "$work/root"
  local r="$work/root"
  mkdir -p "$r/deploy/lib" "$r/deploy/ansible" "$r/deploy/satellite/tests" \
    "$r/resolver" "$r/tts" "$r/satellite" "$r/airplay" "$r/tools/turn_audit"
  cp "$repo/deploy/test-all.sh" "$r/deploy/test-all.sh"
  cp "$repo/deploy/lib/wakeword_env.sh" "$r/deploy/lib/wakeword_env.sh"
  cp "$repo/deploy/satellite/tests/_e2e_lib.sh" "$r/deploy/satellite/tests/"
  cp "$repo/deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh" "$r/deploy/satellite/tests/"
  { cat "$repo/deploy/lib/remote.sh"
    echo 'require_guest_answers() { ev "VM require_guest_answers $*"; [ "${STUB_GUEST:-up}" = up ]; }'
  } > "$r/deploy/lib/remote.sh"
  cat > "$r/deploy/lib/vm_selfheal.sh" <<'EOF'
heal_vm_tmp_mode() { ev "VM heal_tmp host=$VM_HOST"; }
heal_fixture_wakeword_env() { ev "VM heal_env host=$VM_HOST"; }
EOF
  echo 'heal_pipewire_engine_stall() { ev "VM heal_pw host=$VM_HOST"; }' > "$r/deploy/lib/pipewire_stall.sh"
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
curl() { ev "NET curl $*"; }
ansible-playbook() { ev "VM ansible-playbook $*"; }
npx() { ev "VM npx RADIOBOX_LIVE_INTEGRATION=${RADIOBOX_LIVE_INTEGRATION:-unset} RESOLVER_URL=${RESOLVER_URL:-unset} $*"; }
# `bash X`: the real podcast fixture script runs for real (with the real
# bash); any other satellite e2e script is logged with its target env and
# fails when it is the one named in STUB_FAIL_SCRIPT; anything else (the
# local scripts/tests legs) is a LOCAL event.
bash() {
  case "$1" in
    */deploy/satellite/tests/play-stop-podcast-fixture-e2e.sh)
      ev "VM e2e $(basename "$1") start"
      "$REAL_BASH" "$@"; local rc=$?
      ev "VM e2e $(basename "$1") rc=$rc"; return "$rc" ;;
    */deploy/satellite/tests/*)
      ev "VM e2e $(basename "$1") provider=${VM_PROVIDER:-} host=${VM_HOST:-} user=${VM_USER:-}"
      [ "$(basename "$1")" != "${STUB_FAIL_SCRIPT:-}" ] ;;
    *) ev "LOCAL bash $*" ;;
  esac
}
export -f ev cargo npm uv python3 make ssh curl ansible-playbook npx bash
export REAL_BASH="$BASH"

run() {  # run MODE VAR=val ... ; sets RC, OUT, EV
  local mode="$1"; shift
  build_tree
  export EVLOG="$work/events.log"; : > "$EVLOG"
  OUT="$(env -u VM_HOST -u VM_USER -u VM_PORT -u VM_PROVIDER -u SKIP_VM_E2E \
    -u RADIOBOX_TARGET_HOST -u RADIOBOX_TARGET_USER -u RADIOBOX_LIVE_INTEGRATION \
    -u RESOLVER_URL -u STUB_GUEST -u STUB_FAIL_SCRIPT "$@" \
    "$REAL_BASH" "$work/root/deploy/test-all.sh" "$mode" 2>&1)"
  RC=$?
  EV="$(cat "$EVLOG")"
}
first_line() { grep -n -m1 -E "$1" "$EVLOG" | cut -d: -f1; }
last_line() { grep -n -E "$1" "$EVLOG" | tail -n1 | cut -d: -f1; }
target='VM_HOST=guest.test VM_USER=tester'

# --- local layers before / without VM infrastructure -----------------------
run all $target
lastlocal="$(last_line '^LOCAL ')"; firstvm="$(first_line '^(VM|NET) ')"
check "all: green with stubbed VM" '[ $RC = 0 ]'
check "all: local stage ran (cargo, npm test, satellite pytest)" \
  '[[ $EV == *"LOCAL cargo test"* ]] && [[ $EV == *"LOCAL npm test"* ]] && [[ $EV == *"LOCAL uv run pytest tests/"* ]]'
check "all: every local command precedes the first VM contact" \
  '[ -n "$lastlocal" ] && [ -n "$firstvm" ] && [ "$lastlocal" -lt "$firstvm" ]'
check "all: first VM contact is the remote.sh guest probe" \
  '[[ $(sed -n "${firstvm}p" "$EVLOG") == "VM require_guest_answers guest.test 8080" ]]'

run local
check "local: green with no VM target configured" '[ $RC = 0 ] && [[ $OUT == *"local isolated and mocked tests passed"* ]]'
check "local: no VM, ssh, ansible, resolver or network command" \
  '[[ $EV == *"LOCAL cargo test"* ]] && ! grep -qE "^(VM|NET) " "$EVLOG"'

# --- missing / unreachable VM target fails clearly -------------------------
run vm VM_USER=tester
check "vm: VM_HOST unset -> non-zero, names VM_HOST" \
  '[ $RC != 0 ] && [[ $OUT == *"VM stage requires VM_HOST"* ]] && [[ $OUT != *"stage passed"* ]] && [ -z "$EV" ]'
run vm VM_HOST=guest.test
check "vm: VM_USER unset -> non-zero, names VM_USER" \
  '[ $RC != 0 ] && [[ $OUT == *"VM stage requires VM_USER"* ]] && [[ $OUT != *"stage passed"* ]] && [ -z "$EV" ]'
run vm $target STUB_GUEST=down
check "vm: unreachable guest -> non-zero, actionable preflight message, no e2e" \
  '[ $RC != 0 ] && [[ $OUT == *"preflight failed"*"guest.test:8080"*"Start the VM"* ]] && [[ $OUT != *"stage passed"* ]] && [[ $EV != *"VM e2e"* ]]'
run all $target STUB_GUEST=down
check "all: unreachable guest -> make test-all red, not reported successful" \
  '[ $RC != 0 ] && [[ $OUT == *"preflight failed"* ]] && [[ $OUT != *"VM full audio/wake-word e2e stage passed"* ]]'

# --- VM stage on an existing target -----------------------------------------
run vm $target
check "vm: reaches target via remote.sh probe + heals with VM_HOST" \
  '[ $RC = 0 ] && [[ $EV == *"VM require_guest_answers guest.test 8080"* ]] && [[ $EV == *"VM heal_tmp host=guest.test"* ]]'
check "vm: runs wake-word/audio e2e scripts against the target" \
  '[[ $EV == *"VM e2e wakeword-fixture-e2e.sh provider=ssh host=guest.test user=tester"* ]] && [[ $EV == *"VM e2e play-stop-fixture-e2e.sh provider=ssh host=guest.test user=tester"* ]] && [[ $OUT == *"VM full audio/wake-word e2e stage passed"* ]]'
check "vm: never manages the VM lifecycle (no make/deploy)" '! grep -q "^MAKE " "$EVLOG"'
run vm $target STUB_FAIL_SCRIPT=wakeword-fixture-e2e.sh
check "vm: failing e2e script fails the run" \
  '[ $RC != 0 ] && [[ $OUT != *"stage passed"* ]] && [[ $EV != *"wakeword-stop-fixture-e2e.sh"* ]]'
run all $target STUB_FAIL_SCRIPT=episode-topic-e2e.sh
check "all: failing e2e script fails make test-all" '[ $RC != 0 ] && [[ $OUT != *"stage passed"* ]]'

# --- live resolver leg opts in explicitly -----------------------------------
run vm $target
check "vm: live resolver leg sets RADIOBOX_LIVE_INTEGRATION=1 + tunnel RESOLVER_URL and names the file" \
  '[[ $EV == *"VM npx RADIOBOX_LIVE_INTEGRATION=1 RESOLVER_URL=http://127.0.0.1:13000 vitest run tests/integration/podcast.integration.test.ts"* ]]'
check "vm: tunnel opened to the target before the live leg" \
  '[ "$(first_line "^VM ssh .*tester@guest.test")" -lt "$(first_line "^VM npx ")" ]'

# --- podcast fixture skipped without WAVs, stage continues ------------------
check "vm: podcast fixture with WAVs absent exits 0 and prints skip" \
  '[[ $EV == *"VM e2e play-stop-podcast-fixture-e2e.sh rc=0"* ]] && [[ $OUT == *"skip: missing local fixture"*"play-in-our-time.wav"* ]]'
check "vm: stage continues to the next fixture after the skipped podcast" \
  '[ "$(first_line "podcast-fixture-e2e.sh rc=0")" -lt "$(first_line "^VM e2e wake-false-wake-resume-e2e.sh")" ]'

# --- from-scratch target never reached from test-all -------------------------
# The rule (target line WITH its prerequisites) plus its recipe lines.
rule="$(awk '/^test-all:/{on=1; print; next} on && /^[^\t]/{exit} on' "$repo/Makefile")"
prereqs="$(printf '%s\n' "$rule" | sed -n '1{s/^test-all:\([^#]*\).*/\1/;p;}')"
check "Makefile test-all has no prerequisites (no indirect from-scratch / deploy-vm)" \
  '[[ $rule == "test-all:"* ]] && [ -z "${prereqs// /}" ]'
check "Makefile test-all recipe runs only test-all.sh all" \
  '[[ $rule == *"./deploy/test-all.sh all"* ]] && [[ $rule != *"from-scratch"* ]] && [[ $rule != *"MAKE"* ]] && [[ $rule != *"deploy-vm"* ]]'
# What make itself would run for test-all, prerequisites and sub-makes included
# (-n: nothing is executed). MAKE=true: a recursive $(MAKE) line, which make
# runs even under -n, becomes a harmless `true <target>` that still shows in
# the output, and a prerequisite cycle cannot recurse forever.
dry="$(cd "$repo" && command make -n MAKE=true test-all 2>&1)"; dryrc=$?
check "make -n test-all runs only deploy/test-all.sh all" \
  '[ $dryrc = 0 ] && [[ $dry == *"./deploy/test-all.sh all"* ]] && [[ $dry != *"from-scratch"* ]] && [[ $dry != *"deploy-vm"* ]] && [[ $dry != *"make"* ]] && [[ $dry != *"podman"* ]]'
check "test-all.sh never names the from-scratch target or deploy-vm" \
  '! grep -qE "test-from-scratch-deployment|deploy-vm" "$repo/deploy/test-all.sh"'
# Nothing test-all.sh calls (its libs and the e2e scripts) invokes make: a
# `make` (or $(MAKE)) in command position, not a mention inside a message.
check "deploy/lib + satellite e2e scripts never invoke make or name the from-scratch target" \
  '! grep -qE "(^|[;&|(]|\bthen|\bdo)[[:space:]]*(make|\\\$\(MAKE\)|\\\$\{MAKE\})([[:space:]]|$)" "$repo"/deploy/test-all.sh "$repo"/deploy/lib/*.sh "$repo"/deploy/satellite/tests/*.sh && ! grep -q "test-from-scratch-deployment" "$repo"/deploy/lib/*.sh "$repo"/deploy/satellite/tests/*.sh'
run all $target
check "all: no make invocation (so no from-scratch / deploy-vm)" '[ $RC = 0 ] && ! grep -q "^MAKE " "$EVLOG"'

echo "test-harness stage order + VM stage: $pass passed, $fail failed"
[ "$fail" = 0 ]
