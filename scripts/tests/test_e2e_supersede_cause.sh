#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/04 unit 2: _e2e_lib.sh's
# e2e_assert_not_superseded names a live-wake supersede (tts.voice ==
# "skipped_superseded") as an environment failure BEFORE the leg's own
# expectation message, and passes a normal envelope through silently.
# Cannot reproduce the live-wake race itself (only `make test-all` can); the
# literal is pinned against the orchestrator source so a rename reds here.
# shellcheck disable=SC2016  # checks are eval-ed strings
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
lib="$repo/deploy/satellite/tests/_e2e_lib.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

SUPERSEDED='{"result":{"kind":"pick_from","expecting_followup":true,"tts":{"voice":"skipped_superseded"}}}'
NORMAL='{"result":{"kind":"pick_from","expecting_followup":true,"tts":{"voice":"en_GB"}}}'
NO_TTS='{"result":{"state":"playing"}}'

# run_assert <envelope> <leg>: source the lib (VM_HOST set, target load
# deferred: no ssh/network) in a subshell and run ONLY the assertion, then
# exit 0 — so a non-zero exit can come from nothing but the assertion itself.
run_assert() {
  ( VM_HOST=x _E2E_DEFER_TARGET_LOAD=1
    # shellcheck disable=SC1090
    source "$lib"
    e2e_assert_not_superseded "$1" "$2"
    echo "passed-through"
    exit 0 )
}
# run_leg <envelope> <leg>: as above, followed by a leg-style expectation fail.
run_leg() {
  ( VM_HOST=x _E2E_DEFER_TARGET_LOAD=1
    # shellcheck disable=SC1090
    source "$lib"
    e2e_assert_not_superseded "$1" "$2"
    echo "passed-through"
    fail "leg expectation for $2" )
}

OUT="$(run_assert "$SUPERSEDED" "topic ambiguous pick" 2>&1)"; RC=$?
check "superseded envelope: the assertion alone exits non-zero" '[ "$RC" -ne 0 ]'
check "superseded envelope: the assertion stops the leg (no pass-through)" \
  '! printf "%s" "$OUT" | grep -q "passed-through"'
check "superseded envelope names the cause + leg" \
  'printf "%s" "$OUT" | grep -qxF "✗ a live wake superseded this turn (environment, not code): topic ambiguous pick"'

OUT="$(run_leg "$SUPERSEDED" "topic ambiguous pick" 2>&1)"; RC=$?
check "named cause is the first line, ahead of the leg's expectation message" \
  '[ "$(printf "%s\n" "$OUT" | head -n1)" = "✗ a live wake superseded this turn (environment, not code): topic ambiguous pick" ]'
check "leg expectation message never reached for a superseded turn" \
  '! printf "%s" "$OUT" | grep -q "leg expectation"'

OUT="$(run_assert "$NORMAL" "normal leg" 2>&1)"; RC=$?
check "normal envelope: the assertion alone exits zero, silently" \
  '[ "$RC" -eq 0 ] && [ "$OUT" = "passed-through" ]'

OUT="$(run_leg "$NORMAL" "normal leg" 2>&1)"; RC=$?
check "normal envelope passes through to the leg's own check" \
  'printf "%s" "$OUT" | grep -q "^passed-through$" && printf "%s" "$OUT" | grep -qF "✗ leg expectation for normal leg"'
check "normal envelope: no supersede message" '! printf "%s" "$OUT" | grep -q "superseded"'

OUT="$(run_leg "$NO_TTS" "no tts leg" 2>&1)"; RC=$?
check "envelope without tts passes through" 'printf "%s" "$OUT" | grep -q "^passed-through$"'

check "orchestrator still emits the skipped_superseded literal" \
  'grep -q "voice: Some(\"skipped_superseded\"" "$repo/crates/radiobox-orchestrator/src/tts.rs"'

# Every leg that captures a /listen envelope must route it through the assertion.
for f in episode-offer-e2e.sh episode-stepping-e2e.sh episode-topic-e2e.sh follow-up-clarify-e2e.sh; do
  p="$repo/deploy/satellite/tests/$f"
  n_listen="$(grep -cE '^[[:space:]]*[A-Za-z0-9_]+="\$\(listen ' "$p")"
  n_assert="$(grep -c 'e2e_assert_not_superseded ' "$p")"
  check "$f: every captured listen is asserted ($n_listen/$n_assert)" '[ "$n_listen" -gt 0 ] && [ "$n_listen" -eq "$n_assert" ]'
done

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" -eq 0 ]
