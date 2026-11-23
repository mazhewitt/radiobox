#!/usr/bin/env bash
# test_session_artifacts_guard_clean_tree_fast.sh — resolver-packaging,
# "Clean tree passes": when no tracked path matches a session-artifact
# pattern, scripts/check_no_session_artifacts.sh exits successfully AND adds
# no meaningful time to `make test-local`.
#
# "No meaningful time" is asserted as a generous wall-clock BUDGET on one
# completed run (not a sleep): the guard only matches path text, so a clean
# repo-sized list finishes in well under a second; the budget leaves room for
# a loaded machine while still catching a guard that opens files or hangs.

# deliberately no `-e`: rc values are captured and asserted by hand.
# spec: resolver-packaging/clean-tree-passes
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$REPO_ROOT/scripts/check_no_session_artifacts.sh"
BUDGET_S=10

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

now_s() { python3 -c 'import time; print(time.monotonic())'; }
elapsed_ok() { python3 -c "import sys; sys.exit(0 if $2 - $1 <= $BUDGET_S else 1)"; }

# ── 1. a clean, repo-sized tracked-file list (20 000 paths) ────────────────
LIST="$TMP/clean.txt"
python3 - "$LIST" <<'PY'
import sys
with open(sys.argv[1], "w") as f:
    for i in range(20000):
        f.write(f"crates/c{i % 40}/src/module_{i}.rs\n")
PY
t0="$(now_s)"
out="$(bash "$GATE" --files-from "$LIST" 2>&1)"; rc=$?
t1="$(now_s)"
if [[ $rc -eq 0 ]] && grep -q "20000 tracked" <<<"$out"; then
  ok "a clean 20000-path list exits 0 after inspecting every path"
else
  bad "clean list should pass; rc=$rc out=$out"
fi
if elapsed_ok "$t0" "$t1"; then
  ok "the clean 20000-path run finishes within ${BUDGET_S}s"
else
  bad "clean 20000-path run took longer than ${BUDGET_S}s (t0=$t0 t1=$t1)"
fi

# ── 2. the real tree, default enumeration, as test-local runs it ───────────
t0="$(now_s)"
out="$(cd "$REPO_ROOT" && bash "$GATE" 2>&1)"; rc=$?
t1="$(now_s)"
if [[ $rc -eq 0 ]]; then
  ok "the real clean tree passes the guard"
else
  bad "real tree should pass; rc=$rc out=$out"
fi
if elapsed_ok "$t0" "$t1"; then
  ok "the real-tree run finishes within ${BUDGET_S}s"
else
  bad "real-tree run took longer than ${BUDGET_S}s (t0=$t0 t1=$t1)"
fi

echo "----"
echo "session artifact guard clean-tree cost: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
