#!/usr/bin/env bash
# test_check_no_session_artifacts.sh — hardware-free proof of the session-
# artifact tripwire (openspec change remove-committed-bbc-profile, Decision 3
# and the resolver-packaging delta "BBC session material is never tracked in
# version control"). Exercises scripts/check_no_session_artifacts.sh against
# throwaway tracked-file LISTS via --files-from, so no fixture git repo is
# needed, plus one self-check against the real working tree.

# NOTE: deliberately no `-e` — several cases assert NON-zero exit codes and
# capture `rc` manually; `set -e` would abort at the first expected failure.
# spec: resolver-packaging/guard-rejects-a-tracked-browser-profile
# spec: resolver-packaging/guard-rejects-tracked-storage-state
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$REPO_ROOT/scripts/check_no_session_artifacts.sh"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

# mklist <name> <path>... -> echoes the path of a tracked-file list fixture
mklist() {
  local name="$1"; shift
  local f="$TMP/$name.txt"
  printf '%s\n' "$@" > "$f"
  echo "$f"
}

# A realistic clean tracked-file list, reused as the base of every fixture so
# the failing cases differ from the passing case by exactly one line.
CLEAN=(
  "resolver/src/index.ts"
  "resolver/package.json"
  "crates/orchestrator/src/main.rs"
  "satellite/src/wake.py"
  "deploy/test-all.sh"
)

# ── 1. a tracked Chromium profile file FAILS, naming path and pattern ───────
# The fixture is `Default/Preferences`, NOT `Default/Cookies`: a cookie jar is
# independently caught by the basename pattern in case 2, so using it here
# would let the whole `.bbc-profile/` directory pattern be deleted with this
# suite still green (observed during mutation testing).
L="$(mklist profile "${CLEAN[@]}" "resolver/.bbc-profile/Default/Preferences")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'resolver/.bbc-profile/Default/Preferences' <<<"$out"; then
  ok "a tracked browser-profile path fails the gate, naming the path"
else
  bad "expected .bbc-profile/Default/Preferences to fail; rc=$rc out=$out"
fi
if grep -q '\.bbc-profile/' <<<"$out"; then
  ok "the failure names the directory pattern that matched"
else
  bad "failure should name the matched pattern; out=$out"
fi

# and the canonical spec scenario path — .bbc-profile/Default/Cookies — fails
# too (it matches both the directory and the basename pattern)
L="$(mklist profile-cookies "${CLEAN[@]}" "resolver/.bbc-profile/Default/Cookies")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'resolver/.bbc-profile/Default/Cookies' <<<"$out"; then
  ok "the spec scenario path .bbc-profile/Default/Cookies fails the gate"
else
  bad "expected the spec scenario path to fail; rc=$rc out=$out"
fi

# ── 2. profile artifacts fail on BASENAME too, outside .bbc-profile/ ────────
# The directory could be named anything next time; the cookie jar cannot.
for p in "resolver/.chrome-probe/Default/Cookies" \
         "resolver/.chrome-probe/Default/Login Data" \
         "resolver/.chrome-probe/Default/Login Data For Account" \
         "resolver/.chrome-probe/Default/heavy_ad_intervention_opt_out.db.pma"; do
  L="$(mklist "basename-$RANDOM" "${CLEAN[@]}" "$p")"
  out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
  if [[ $rc -ne 0 ]] && grep -qF "$p" <<<"$out"; then
    ok "a tracked '$(basename "$p")' fails regardless of its directory"
  else
    bad "expected '$p' to fail; rc=$rc out=$out"
  fi
done

# ── 3. captured storage state fails ANYWHERE in the tree ───────────────────
for p in "bbc-storage-state.json" \
         "resolver/bbc-storage-state.json" \
         "deploy/fixtures/bbc-storage-state-vm.json"; do
  L="$(mklist "state-$RANDOM" "${CLEAN[@]}" "$p")"
  out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
  if [[ $rc -ne 0 ]] && grep -qF "$p" <<<"$out"; then
    ok "tracked storage state '$p' fails the gate"
  else
    bad "expected '$p' to fail; rc=$rc out=$out"
  fi
done

# ── 4. stale resolver test_output logs fail ────────────────────────────────
L="$(mklist logs "${CLEAN[@]}" "resolver/test_output_bbc.log")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'resolver/test_output_bbc.log' <<<"$out"; then
  ok "a tracked resolver/test_output*.log fails the gate"
else
  bad "expected resolver/test_output_bbc.log to fail; rc=$rc out=$out"
fi

# ── 5. every offender is reported, not just the first ──────────────────────
L="$(mklist multi "${CLEAN[@]}" \
      "resolver/.bbc-profile/Default/Cookies" \
      "resolver/test_output.log" \
      "bbc-storage-state.json")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] \
   && grep -q 'resolver/.bbc-profile/Default/Cookies' <<<"$out" \
   && grep -q 'resolver/test_output.log' <<<"$out" \
   && grep -q 'bbc-storage-state.json' <<<"$out"; then
  ok "all three offenders are named in one run"
else
  bad "expected all three offenders named; rc=$rc out=$out"
fi

# ── 6. a clean list PASSES ─────────────────────────────────────────────────
L="$(mklist clean "${CLEAN[@]}")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "a clean tracked-file list passes"
else
  bad "clean list should pass; rc=$rc out=$out"
fi
# and it must report the count it actually inspected — a filter that silently
# matches nothing also exits 0.
if grep -q "${#CLEAN[@]} tracked" <<<"$out"; then
  ok "the gate reports the ${#CLEAN[@]} tracked paths it inspected"
else
  bad "expected '${#CLEAN[@]} tracked' in the clean output; out=$out"
fi

# ── 7. near-miss names must NOT fire (anchored, not substring) ─────────────
# 'Cookies' as a basename is the artifact; 'cookies.ts' source is not.
L="$(mklist near-miss "${CLEAN[@]}" \
      "resolver/src/cookies.ts" \
      "docs/Cookies.md" \
      "crates/common/src/login_data.rs" \
      "resolver/tests/fixtures/bbc-storage-state.md" \
      "tools/test_output.rs")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "source files with artifact-adjacent names do not trip the gate"
else
  bad "near-miss names should pass; rc=$rc out=$out"
fi

# ── 8. an empty/missing list is an ERROR, never a silent pass ──────────────
# Enumerating nothing exits 0 and disarms the tripwire where nobody looks.
out="$(bash "$GATE" --files-from "$TMP/does-not-exist.txt" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]]; then
  ok "a missing --files-from list is an explicit error"
else
  bad "missing list should fail loudly; rc=$rc out=$out"
fi
L="$(mklist empty)"; : > "$L"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qi 'empty\|enumerate' <<<"$out"; then
  ok "an empty tracked-file list fails with an explicit error"
else
  bad "empty list should fail loudly; rc=$rc out=$out"
fi

# ── 9. REAL-REPO SELF-CHECK ────────────────────────────────────────────────
# The whole point of the change: the real tree must be clean, and the default
# (no --files-from) enumeration must actually see a real number of files.
out="$(cd "$REPO_ROOT" && bash "$GATE" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "the real working tree carries no tracked session artifacts"
else
  bad "real-repo gate should pass; rc=$rc out=$out"
fi
real_n="$(sed -nE 's/.*[^0-9]([0-9]+) tracked.*/\1/p' <<<"$out" | head -1)"
if [[ -n "$real_n" ]] && (( real_n >= 500 )); then
  ok "the default enumeration inspected $real_n tracked paths (>= 500)"
else
  bad "default enumeration looks empty or missing a count; out=$out"
fi

echo "----"
echo "session artifact gate: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
