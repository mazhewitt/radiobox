#!/usr/bin/env bash
# test-harness capability: the laptop runbook (deploy/TESTING.md), the order
# of the layers in a full `make test-all`, the SKIP_VM_E2E=1 partial run, and
# that test-all never reaches the Pi. Drives the REAL deploy/test-all.sh and
# the REAL deploy/lib/corpus_replay.sh (copied fresh into a temp tree per run)
# with every effectful command stubbed as an exported bash function that
# appends to an event log (no temp executables: macOS fresh-exec stall).
# Proves:
#  - TESTING.md documents test-all = local + Fusion VM, the from-scratch
#    target = deploy-vm then test-all (structural update.yml changes only),
#    the preconditions, VM ownership, SKIP_VM_E2E=1, podcast live tests and
#    links TEST_STRATEGY.md;
#  - `all` runs local, then the corpus-replay leg (loud SKIP off the Studio or
#    with Ollama down), then the VM e2e stage; never touches Lima; stops at
#    the first failed layer;
#  - SKIP_VM_E2E=1 runs local + corpus replay only, prints PARTIAL RUN and
#    says full audio/wake-word e2e was not validated;
#  - test-all never names or contacts the Pi; Pi validation lives in the
#    separate test-pi-connection / verify-pi / verify-pi-full targets.
# shellcheck disable=SC2016,SC2034  # checks are eval-ed strings
# spec: test-harness/developer-reads-laptop-test-runbook
# spec: test-harness/full-laptop-run-executes-layers-in-order
# spec: test-harness/partial-run-can-skip-utm-explicitly
# spec: test-harness/pi-validation-stays-outside-make-test-all
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# --- runbook ----------------------------------------------------------------
doc="$(cat "$repo/deploy/TESTING.md")"
check "runbook: make test-all = local + Fusion VM" \
  '[[ $doc == *"\`make test-all\` = **local + Fusion VM**"* ]]'
check "runbook: from-scratch = make deploy-vm followed by make test-all" \
  '[[ $doc == *"\`make test-from-scratch-deployment\`"*"\`make deploy-vm\` followed by \`make test-all\`"* ]]'
check "runbook: from-scratch only for structural bootstrap changes to update.yml" \
  '[[ $doc == *"Run it only for structural bootstrap changes to \`update.yml\`"* ]]'
check "runbook: local preconditions (Rust, Node, Python)" \
  '[[ $doc == *"Required local tools:"*"Rust and Cargo"*"Node.js and npm"*"Python 3"* ]]'
check "runbook: Fusion VM, VPN/BBC, BBC session, Ollama, Chromium, audio preconditions" \
  '[[ $doc == *"Fusion VM prerequisites:"* ]] && [[ $doc == *"already-running Fusion Linux guest"* ]] && [[ $doc == *"BBC/VPN credentials and BBC session state"* ]] && [[ $doc == *"Ollama reachable"* ]] && [[ $doc == *"Chromium"*"healthy"* ]] && [[ $doc == *"audio input/output configured"* ]] && [[ $doc == *"UK VPN active"* ]]'
check "runbook: VM already running, never lifecycle-managed" \
  '[[ $doc == *"The VM target must already be running"* ]] && [[ $doc == *"never lifecycle-managed by the harness"* ]] && [[ $doc == *"**never** starts, stops"* ]]'
check "runbook: SKIP_VM_E2E=1 partial run documented" \
  '[[ $doc == *"make test-all SKIP_VM_E2E=1"* ]]'
check "runbook: podcast live integration tests + network requirements" \
  '[[ $doc == *"Podcast live integration tests (\`podcast.integration.test.ts\`)"*"real BBC RSS feeds"*"No VPN is required for Tier 1 RSS"* ]]'
check "runbook: links back to TEST_STRATEGY.md" \
  '[[ $doc == *"](../TEST_STRATEGY.md)"* ]] && [ -f "$repo/TEST_STRATEGY.md" ]'

# --- harness runs -----------------------------------------------------------
build_tree() {
  rm -rf "$work/root"
  local r="$work/root"
  mkdir -p "$r/deploy/lib" "$r/deploy/ansible" "$r/deploy/satellite/tests" "$r/resolver" "$r/tts" \
    "$r/satellite" "$r/airplay" "$r/tools/turn_audit"
  cp "$repo/deploy/test-all.sh" "$r/deploy/test-all.sh"
  { cat "$repo/deploy/lib/remote.sh"
    echo 'require_guest_answers() { ev "VM require_guest_answers $*"; }'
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
  # The real corpus-replay gate, with only its three effectful seams stubbed.
  { cat "$repo/deploy/lib/corpus_replay.sh"
    echo 'corpus_replay_host() { echo "${STUB_HOST:-dev-laptop}"; }'
    echo 'corpus_replay_ollama_up() { ev "CORPUS probe"; [ "${STUB_OLLAMA:-up}" = up ]; }'
    echo 'corpus_replay_exec() { ev "CORPUS exec"; [ "${STUB_CORPUS_FAIL:-0}" = 0 ]; }'
  } > "$r/deploy/lib/corpus_replay.sh"
}

ev() { printf '%s\n' "$*" >> "$EVLOG"; }
cargo() { ev "LOCAL cargo $*"; [ "${STUB_LOCAL_FAIL:-0}" = 0 ]; }
npm() { ev "LOCAL npm $*"; }
uv() { ev "LOCAL uv $*"; }
python3() { ev "LOCAL python3 $*"; }
make() { ev "MAKE $*"; }
ssh() { ev "VM ssh $*"; }
curl() { ev "NET curl $*"; }
limactl() { ev "LIMA limactl $*"; }
ansible() { ev "VM ansible $*"; }
ansible-playbook() { ev "VM ansible-playbook $*"; }
npx() { ev "VM npx $*"; }
bash() {
  case "$1" in
    */deploy/satellite/tests/*) ev "VM e2e $(basename "$1") host=${VM_HOST:-}" ;;
    *) ev "LOCAL bash $*" ;;
  esac
}
export -f ev cargo npm uv python3 make ssh curl limactl ansible ansible-playbook npx bash
export REAL_BASH="$BASH"

run() {  # run MODE VAR=val ... ; sets RC, OUT, EV
  local mode="$1"; shift
  build_tree
  export EVLOG="$work/events.log"; : > "$EVLOG"
  OUT="$(env -u VM_HOST -u VM_USER -u VM_PORT -u VM_PROVIDER -u SKIP_VM_E2E \
    -u RADIOBOX_CORPUS_REPLAY -u RADIOBOX_TARGET_HOST -u RADIOBOX_TARGET_USER \
    -u STUB_HOST -u STUB_OLLAMA -u STUB_CORPUS_FAIL -u STUB_LOCAL_FAIL "$@" \
    "$REAL_BASH" "$work/root/deploy/test-all.sh" "$mode" 2>&1)"
  RC=$?
  EV="$(cat "$EVLOG")"
}
first_line() { grep -n -m1 -E "$1" "$EVLOG" | cut -d: -f1; }
last_line() { grep -n -E "$1" "$EVLOG" | tail -n1 | cut -d: -f1; }
target='VM_HOST=guest.test VM_USER=tester'

# --- full run: local, corpus replay, VM e2e, in that order ------------------
run all $target RADIOBOX_CORPUS_REPLAY=1
lastlocal="$(last_line '^LOCAL ')"; corpus="$(first_line '^CORPUS exec')"
lastcorpus="$(last_line '^CORPUS ')"; firstvm="$(first_line '^(VM|NET) ')"
check "all: green with every layer stubbed" '[ $RC = 0 ]'
check "all: local stage runs isolated unit + mocked tests first" \
  '[[ $EV == *"LOCAL cargo test"* ]] && [[ $EV == *"LOCAL npm test"* ]] && [ -n "$lastlocal" ] && [ -n "$corpus" ] && [ "$lastlocal" -lt "$corpus" ]'
check "all: corpus-replay leg runs after local, before any VM contact" \
  '[ -n "$firstvm" ] && [ "$lastcorpus" -lt "$firstvm" ] && [[ $OUT == *"PASS corpus-replay"* ]]'
check "all: then the dev-VM full wake-word/audio e2e stage" \
  '[[ $EV == *"VM e2e wakeword-fixture-e2e.sh host=guest.test"* ]] && [[ $EV == *"VM e2e play-stop-fixture-e2e.sh host=guest.test"* ]] && [[ $OUT == *"VM full audio/wake-word e2e stage passed"* ]]'
check "all: never contacts Lima" '! grep -qi "lima" "$EVLOG" && ! grep -qi "lima" <<<"$OUT"'

run all $target
check "all: corpus replay skips loudly off the prod Studio, VM stage still runs" \
  '[ $RC = 0 ] && [[ $OUT == *"SKIP corpus-replay (not on the prod Studio)"* ]] && [[ $EV != *"CORPUS exec"* ]] && [[ $EV == *"VM e2e"* ]]'
run all $target STUB_HOST=Mac-Studio STUB_OLLAMA=down
check "all: corpus replay skips loudly when Ollama does not answer" \
  '[ $RC = 0 ] && [[ $OUT == *"SKIP corpus-replay (Ollama at 127.0.0.1:11434 not answering)"* ]] && [[ $EV != *"CORPUS exec"* ]]'

run all $target STUB_LOCAL_FAIL=1
check "all: failed local layer -> non-zero, no corpus replay, no VM" \
  '[ $RC != 0 ] && [[ $EV != *"CORPUS"* ]] && ! grep -qE "^(VM|NET) " "$EVLOG"'
run all $target RADIOBOX_CORPUS_REPLAY=1 STUB_CORPUS_FAIL=1
check "all: failed corpus-replay layer -> non-zero, no VM" \
  '[ $RC != 0 ] && [[ $OUT == *"corpus replay failed"* ]] && ! grep -qE "^(VM|NET) " "$EVLOG"'

# --- partial run -------------------------------------------------------------
run all $target SKIP_VM_E2E=1 RADIOBOX_CORPUS_REPLAY=1
check "partial: green, local + corpus replay ran" \
  '[ $RC = 0 ] && [[ $EV == *"LOCAL cargo test"* ]] && [[ $EV == *"CORPUS exec"* ]]'
check "partial: VM stage skipped, nothing contacted" '! grep -qE "^(VM|NET) " "$EVLOG"'
check "partial: explicit PARTIAL RUN skip message" \
  '[[ $OUT == *"PARTIAL RUN: skipping VM full audio/wake-word e2e because SKIP_VM_E2E=1."* ]]'
check "partial: reports full audio/wake-word e2e not validated" \
  '[[ $OUT == *"PARTIAL RUN: this run validated local stages only and did not test full audio or wake-word end-to-end behaviour."* ]] && [[ $OUT != *"VM full audio/wake-word e2e stage passed"* ]]'

# --- Pi stays outside test-all -----------------------------------------------
run all $target RADIOBOX_CORPUS_REPLAY=1
check "pi: no event addresses the Pi (only the VM guest)" \
  '[ $RC = 0 ] && ! grep -qiE "\bpi\b|radiobox-pi([^a-z]|$)|target=pi" "$EVLOG"'
check "pi: every ansible call is limited to the VM" \
  '! grep -E "^VM ansible" "$EVLOG" | grep -vq -- "--limit radiobox-vm"'
check "pi: test-all.sh code never names the Pi or a Pi target" \
  '! grep -vE "^[[:space:]]*#" "$repo/deploy/test-all.sh" | grep -qE "radiobox-pi([^a-z]|$)|target=pi|--limit pi|verify-pi|update-pi|deploy-pi|test-pi-connection"'
dry="$(cd "$repo" && command make -n MAKE=true test-all 2>&1)"; dryrc=$?
check "pi: make -n test-all runs no Pi target" \
  '[ $dryrc = 0 ] && [[ $dry == *"./deploy/test-all.sh all"* ]] && ! grep -qE "\bpi\b|radiobox-pi" <<<"$dry"'
for t in test-pi-connection verify-pi verify-pi-full; do
  d="$(cd "$repo" && command make -n "$t" 2>&1)"
  check "pi: separate make $t targets the Pi" '[[ $d == *"ansible"*" pi "* ]] || [[ $d == *"--limit pi"* ]]'
done

echo "test-harness runbook, layer order, partial run, Pi outside: $pass passed, $fail failed"
[ "$fail" = 0 ]
