#!/usr/bin/env bash
# test_check_source_file_size.sh — hardware-free proof of the 800-line crossing
# tripwire (.scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md,
# Decision 2 item 2 + Decision 3). Exercises scripts/check-source-file-size.sh
# against throwaway git fixture repos via --root/--bound/--slack, plus one
# self-check against the real working tree that asserts COUNTS, not just exit 0.

# NOTE: deliberately no `-e` — several cases assert NON-zero exit codes and
# capture `rc` manually; `set -e` would abort at the first expected failure.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$REPO_ROOT/scripts/check-source-file-size.sh"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass=0; fail=0
ok()   { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad()  { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

# ── fixture helpers ─────────────────────────────────────────────────────────

# mkrepo <name> -> echoes the path of a fresh git repo
mkrepo() {
  local d="$TMP/$1"
  mkdir -p "$d/scripts"
  git init -q "$d"
  echo "$d"
}

# mkfile <repo> <relpath> <nlines>
mkfile() {
  local repo="$1" rel="$2" n="$3" i
  mkdir -p "$repo/$(dirname "$rel")"
  : > "$repo/$rel"
  for ((i = 0; i < n; i++)); do printf 'line\n' >> "$repo/$rel"; done
}

# mkbaseline <repo> <"lines<TAB>path" ...>
mkbaseline() {
  local repo="$1"; shift
  {
    printf '# fixture baseline\n'
    printf '%s\n' "$@"
  } > "$repo/scripts/source-file-size-baseline.txt"
}

# Fixtures use a 10-line bound and a 5-line growth band so we never have to
# generate 800-line files. The predicate is identical, only the constants move.
gate() {  # gate <repo> [extra args...]
  local repo="$1"; shift
  bash "$GATE" --root "$repo" --bound 10 --slack 5 "$@"
}

# ── 1. a file NOT in the baseline, over the bound, FAILS ────────────────────
R="$(mkrepo new-crossing)"
mkfile "$R" crates/demo/src/big.rs 11
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/big.rs' <<<"$out"; then
  ok "a new file at bound+1 fails the gate"
else
  bad "expected a new 11-line file to fail; rc=$rc out=$out"
fi

# the failure must tell the developer how to accept it deliberately
if grep -q -- '--update-baseline' <<<"$out"; then
  ok "the failure message names the --update-baseline accept path"
else
  bad "failure message should name --update-baseline; out=$out"
fi

# a failing run must NOT self-heal the baseline
before="$(cat "$R/scripts/source-file-size-baseline.txt")"
gate "$R" >/dev/null 2>&1; rc=$?
if [[ $rc -eq 1 ]] && [[ "$before" == "$(cat "$R/scripts/source-file-size-baseline.txt")" ]]; then
  ok "a failing run leaves the baseline byte-identical"
else
  bad "a failing run must not rewrite the baseline"
fi

# ── 2. exactly at the bound PASSES (strict >) ───────────────────────────────
R="$(mkrepo at-bound)"
mkfile "$R" crates/demo/src/edge.rs 10
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "a file exactly at the bound passes (comparison is strictly >)"
else
  bad "10 lines at bound 10 should pass; rc=$rc out=$out"
fi

# ── 3. a grandfathered file inside the growth band PASSES ───────────────────
R="$(mkrepo in-band)"
mkfile "$R" crates/demo/src/grand.rs 25
mkbaseline "$R" "$(printf '20\tcrates/demo/src/grand.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "a grandfathered file at anchor+slack passes"
else
  bad "anchor 20 + slack 5 = 25 should pass; rc=$rc out=$out"
fi

# ── 4. a grandfathered file PAST the growth band FAILS ──────────────────────
R="$(mkrepo out-of-band)"
mkfile "$R" crates/demo/src/grand.rs 26
mkbaseline "$R" "$(printf '20\tcrates/demo/src/grand.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/grand.rs' <<<"$out" && grep -q '20' <<<"$out"; then
  ok "a grandfathered file at anchor+slack+1 fails, naming its anchor"
else
  bad "anchor 20 + 6 lines should fail; rc=$rc out=$out"
fi

# ── 5. a stale-high anchor exits 0 but emits an advisory naming both numbers ─
R="$(mkrepo stale-high)"
mkfile "$R" crates/demo/src/shrunk.rs 14
mkbaseline "$R" "$(printf '20\tcrates/demo/src/shrunk.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] \
   && grep -qi 'stale-high' <<<"$out" \
   && grep -q '20' <<<"$out" && grep -q '14' <<<"$out"; then
  ok "a stale-high anchor passes with an advisory naming anchor and current size"
else
  bad "expected exit 0 + stale-high advisory naming 20 and 14; rc=$rc out=$out"
fi

# a file still inside the band must NOT produce the advisory
R="$(mkrepo not-stale)"
mkfile "$R" crates/demo/src/steady.rs 16
mkbaseline "$R" "$(printf '20\tcrates/demo/src/steady.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] && ! grep -qi 'stale-high' <<<"$out"; then
  ok "a file within slack of its anchor produces no stale-high advisory"
else
  bad "16 vs anchor 20 (slack 5) should be quiet; rc=$rc out=$out"
fi

# ── 6. --update-baseline LOWERS a stale-high entry ─────────────────────────
R="$(mkrepo update-lowers)"
mkfile "$R" crates/demo/src/shrunk.rs 14
mkbaseline "$R" "$(printf '20\tcrates/demo/src/shrunk.rs')"
gate "$R" --update-baseline >/dev/null 2>&1
if grep -qx "$(printf '14\tcrates/demo/src/shrunk.rs')" "$R/scripts/source-file-size-baseline.txt"; then
  ok "--update-baseline lowers a stale-high anchor to the current size"
else
  bad "expected the anchor lowered to 14; got: $(cat "$R/scripts/source-file-size-baseline.txt")"
fi

# ── 7. --update-baseline must NOT re-anchor a PASSING entry (Decision 3) ────
# bbc.rs analogue: anchor 20, on disk at 24 — inside the band, passing. An
# unrelated new crossing is accepted. The passing anchor must stay 20, not 24;
# otherwise every acceptance grants every over-bound file a fresh +slack.
R="$(mkrepo no-reanchor)"
mkfile "$R" crates/demo/src/grand.rs 24
mkfile "$R" crates/demo/src/newbig.rs 12
mkbaseline "$R" "$(printf '20\tcrates/demo/src/grand.rs')"
gate "$R" --update-baseline >/dev/null 2>&1; rc=$?
bl="$R/scripts/source-file-size-baseline.txt"
if [[ $rc -eq 0 ]] && grep -qx "$(printf '20\tcrates/demo/src/grand.rs')" "$bl" \
   && ! grep -q "$(printf '24\tcrates/demo/src/grand.rs')" "$bl"; then
  ok "--update-baseline leaves a passing entry's anchor byte-for-byte unchanged"
else
  bad "passing anchor was re-anchored; got: $(cat "$bl")"
fi
if grep -qx "$(printf '12\tcrates/demo/src/newbig.rs')" "$bl"; then
  ok "--update-baseline adds the newly-crossed file"
else
  bad "expected newbig.rs added at 12; got: $(cat "$bl")"
fi
# and the accepted tree is now green
gate "$R" >/dev/null 2>&1
if [[ $? -eq 0 ]]; then
  ok "the tree is green after --update-baseline"
else
  bad "gate should pass after accepting"
fi

# ── 8. --update-baseline RAISES only a currently-failing entry ──────────────
R="$(mkrepo update-raises)"
mkfile "$R" crates/demo/src/grand.rs 30
mkbaseline "$R" "$(printf '20\tcrates/demo/src/grand.rs')"
gate "$R" --update-baseline >/dev/null 2>&1
if grep -qx "$(printf '30\tcrates/demo/src/grand.rs')" "$R/scripts/source-file-size-baseline.txt"; then
  ok "--update-baseline raises a currently-failing entry to its current size"
else
  bad "expected the failing anchor raised to 30; got: $(cat "$R/scripts/source-file-size-baseline.txt")"
fi

# ── 9. --update-baseline DROPS entries that fell under the bound or vanished ─
R="$(mkrepo update-drops)"
mkfile "$R" crates/demo/src/shrunk.rs 4
mkbaseline "$R" \
  "$(printf '20\tcrates/demo/src/shrunk.rs')" \
  "$(printf '20\tcrates/demo/src/gone.rs')"
gate "$R" --update-baseline >/dev/null 2>&1
if ! grep -q 'shrunk.rs' "$R/scripts/source-file-size-baseline.txt" \
   && ! grep -q 'gone.rs' "$R/scripts/source-file-size-baseline.txt"; then
  ok "--update-baseline drops entries whose file shrank under the bound or vanished"
else
  bad "expected both entries dropped; got: $(cat "$R/scripts/source-file-size-baseline.txt")"
fi

# ── 10. a non-ASCII path over the bound must FAIL, not be silently skipped ──
# With default core.quotePath=true, `git ls-files` C-quotes such a path and
# wraps it in literal double quotes, so it fails `[[ -f $p ]]` and disappears.
R="$(mkrepo non-ascii)"
mkfile "$R" 'crates/demo/src/café.rs' 11
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'caf' <<<"$out"; then
  ok "a non-ASCII source path over the bound fails the gate (quotePath=false)"
else
  bad "non-ASCII path was silently skipped; rc=$rc out=$out"
fi

# ── 11. excluded trees and test files are not checked ───────────────────────
R="$(mkrepo exclusions)"
mkfile "$R" crates/demo/tests/big_it.rs 99
mkfile "$R" crates/demo/src/router_tests.rs 99
mkfile "$R" resolver/src/thing.spec.ts 99
mkfile "$R" deploy/scripts/whatever.py 99
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "tests/, *_tests.rs, *.spec.ts and non-source trees are excluded"
else
  bad "exclusion filter let something through; out=$out"
fi

# ── 12. a malformed baseline is a hard error, never a silent pass ───────────
R="$(mkrepo malformed)"
mkfile "$R" crates/demo/src/big.rs 11
mkbaseline "$R" "not-a-number	crates/demo/src/x.rs"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qi 'baseline' <<<"$out"; then
  ok "a non-numeric baseline line is a hard error"
else
  bad "malformed baseline should hard-error; rc=$rc out=$out"
fi

# an anchor at or under the bound means the file was decomposed — hard error
R="$(mkrepo bad-anchor)"
mkfile "$R" crates/demo/src/small.rs 3
mkbaseline "$R" "$(printf '9\tcrates/demo/src/small.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qi 'baseline' <<<"$out"; then
  ok "a baseline anchor at or under the bound is a hard error"
else
  bad "anchor 9 under bound 10 should hard-error; rc=$rc out=$out"
fi

# a duplicate path is a hard error (a botched merge must not disarm the gate)
R="$(mkrepo dup-path)"
mkfile "$R" crates/demo/src/grand.rs 21
mkbaseline "$R" \
  "$(printf '20\tcrates/demo/src/grand.rs')" \
  "$(printf '99\tcrates/demo/src/grand.rs')"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qi 'duplicate' <<<"$out"; then
  ok "a duplicate baseline path is a hard error"
else
  bad "duplicate baseline path should hard-error; rc=$rc out=$out"
fi

# ── 13. a final line with NO trailing newline still counts ──────────────────
# `wc -l` counts newline characters, so an 11-line file whose last line lacks
# the trailing \n reads as 10 and slips under an 11-line bound. Python sources
# and hand-edited files routinely lack it. This is a silent exemption of
# exactly the class the gate exists to catch.
R="$(mkrepo no-trailing-newline)"
mkdir -p "$R/crates/demo/src"
{ for ((i = 0; i < 10; i++)); do printf 'line\n'; done; printf 'no-trailing-newline'; } \
  > "$R/crates/demo/src/ragged.rs"
mkbaseline "$R"
# sanity: the fixture really is the shape we think it is
if [[ "$(wc -l < "$R/crates/demo/src/ragged.rs" | tr -d ' ')" -eq 10 \
   && "$(awk 'END { print NR }' "$R/crates/demo/src/ragged.rs")" -eq 11 ]]; then
  ok "fixture is genuinely ragged (wc -l says 10, real line count is 11)"
else
  bad "ragged fixture is not shaped as intended"
fi
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/ragged.rs' <<<"$out"; then
  ok "an 11-line file with no trailing newline fails an 10-line bound"
else
  bad "ragged 11-line file slipped under the bound; rc=$rc out=$out"
fi

# ── 13b. spec-traceability tag lines are not counted ────────────────────────
# `// spec: <capability>/<scenario-slug>` (scripts/spec_trace.py) links a test
# to the OpenSpec scenario it proves. The tags are written by a tool, one line
# per linked test, into files with inline tests. Counting them would let
# annotations use up a file's growth band and trip the gate on a diff that
# changed no code. Only the exact tag form is exempt: any other comment,
# including one that merely starts `spec:`, still counts.
R="$(mkrepo spec-tags)"
mkdir -p "$R/crates/demo/src" "$R/satellite/src"
{ for ((i = 0; i < 10; i++)); do printf 'line\n'; done
  printf '    // spec: live-radio/unknown-station-name\n'
  printf '// spec: playback/stop-does-not-switch-the-provider\n'; } \
  > "$R/crates/demo/src/tagged.rs"
{ for ((i = 0; i < 10; i++)); do printf 'line\n'; done
  printf '# spec: wake-word-loop/a-different-utterance-still-supersedes\n'; } \
  > "$R/satellite/src/tagged.py"
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "10 code lines plus spec tag lines pass a 10-line bound (tags are not counted)"
else
  bad "spec tag lines were counted against the bound; rc=$rc out=$out"
fi
R="$(mkrepo spec-lookalikes)"
mkdir -p "$R/crates/demo/src"
{ for ((i = 0; i < 10; i++)); do printf 'line\n'; done
  printf '// spec: only a RESOLVED follow-up\n'; } > "$R/crates/demo/src/prose.rs"
{ for ((i = 0; i < 10; i++)); do printf 'line\n'; done
  printf 'let x = 1; // spec: live-radio/unknown-station-name\n'; } > "$R/crates/demo/src/trailing.rs"
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/prose.rs' <<<"$out" \
   && grep -q 'crates/demo/src/trailing.rs' <<<"$out"; then
  ok "a comment that only resembles a tag, or a tag after code, still counts"
else
  bad "a non-tag line was exempted from the count; rc=$rc out=$out"
fi

# ── 14. --update-baseline generates a header when the baseline has none ─────
# Every other fixture calls mkbaseline, which writes a '# fixture baseline'
# comment first, so only the preserve-existing-header branch gets exercised.
# The from-scratch generation branch ships to anyone running --update-baseline
# against a fresh baseline file.
R="$(mkrepo header-generation)"
mkfile "$R" crates/demo/src/big.rs 12
: > "$R/scripts/source-file-size-baseline.txt"   # exists, but no comment lines
gate "$R" --update-baseline >/dev/null 2>&1
bl="$R/scripts/source-file-size-baseline.txt"
if grep -q '^#' "$bl" \
   && grep -q 'oversized-source-files' "$bl" \
   && grep -q -- '--update-baseline' "$bl" \
   && grep -qE '^12	crates/demo/src/big\.rs$' "$bl"; then
  ok "--update-baseline generates a documented header when none exists"
else
  bad "generated baseline lacks a usable header or the entry; got: $(cat "$bl")"
fi
# and the generated file must survive a re-read by the gate itself
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "the generated baseline parses cleanly on the next run"
else
  bad "generated baseline failed to re-parse; rc=$rc out=$out"
fi

# ── 15. REAL-REPO SELF-CHECK — assert the COUNTS, not just exit 0 ───────────
# A pathspec or filter that silently matches nothing also exits 0. The expected
# set is recomputed here with an independent reference pipeline, so a filter
# edit that drops a whole tree turns this red.
out="$(cd "$REPO_ROOT" && bash "$GATE" 2>&1)"; rc=$?
expected_checked="$(cd "$REPO_ROOT" && git -c core.quotePath=false ls-files \
    --cached --others --exclude-standard -- crates resolver satellite airplay tts tools \
  | grep -E '^(crates/[^/]+|resolver|satellite|airplay|tts|tools/[^/]+)/src/.*\.(rs|ts|py)$' \
  | grep -vE '/tests?/|(_tests?|\.test|\.spec)\.(rs|ts|py)$|/tests?\.rs$|\.d\.ts$|egg-info|__pycache__' \
  | LC_ALL=C sort -u | wc -l | tr -d ' ')"
expected_grand="$(grep -cE '^[0-9]+	' "$REPO_ROOT/scripts/source-file-size-baseline.txt")"
if [[ $rc -eq 0 ]]; then
  ok "the real working tree passes the gate against the committed baseline"
else
  bad "real-repo gate should pass; rc=$rc out=$out"
fi
if grep -q "$expected_checked files checked" <<<"$out" && [[ "$expected_checked" -ge 250 ]]; then
  ok "the gate checked $expected_checked real source files (independently recomputed, >= 250)"
else
  bad "expected '$expected_checked files checked' in output; out=$out"
fi
# The literal is the committed baseline's entry count; it moves whenever a
# grandfathered file is decomposed below the bound (bbc-episode-navigation
# split the inline test modules out of follow_up.rs and on_demand.rs: 25 → 23;
# bbc-episode-stepping lifted the selector out of spotify/episodes.rs: 23 → 22;
# config-test-builder shrank whatsapp_inbound.rs under the bound: 22 → 21;
# spotify-track-play-refused-silent moved the inline test module out of
# spotify/playback.rs: 20 → 19).
if grep -q "$expected_grand grandfathered" <<<"$out" && [[ "$expected_grand" -eq 19 ]]; then
  ok "the gate reports $expected_grand grandfathered entries (baseline has 19)"
else
  bad "expected '$expected_grand grandfathered' and 19 baseline entries; out=$out"
fi

# ── 16. jj WORKSPACE — enumeration must not depend on .git ─────────────────
# CLAUDE.md mandates prod deploys from a jj workspace (`jj workspace add`), and
# a jj workspace has .jj but NO .git. Enumerating with `git ls-files` there
# exits 128, which under `set -euo pipefail` aborted the whole gate — so
# `make test-local` could never pass in the one tree deploys are required to
# run from (observed 2026-08-30 deploying the wake VAD knob).
if command -v jj >/dev/null 2>&1; then
  P="$TMP/jj-parent"
  mkdir -p "$P/scripts"
  ( cd "$P" && jj git init >/dev/null 2>&1 )
  mkfile "$P" crates/demo/src/big.rs 11
  mkbaseline "$P"
  ( cd "$P" && jj commit -m fixture >/dev/null 2>&1 )
  W="$TMP/jj-workspace"
  # jj 0.47 (seen 2026-11-25) gives a workspace its own Git worktree by
  # default, so it has a .git file after all. `--no-colocate` keeps the old
  # layout, which every workspace made by an earlier jj still has.
  jj_ws_flags=()
  if jj workspace add --help 2>/dev/null | grep -q -- '--no-colocate'; then
    jj_ws_flags=(--no-colocate)
  fi
  ( cd "$P" && jj workspace add "${jj_ws_flags[@]}" "$W" >/dev/null 2>&1 )

  if [[ -e "$W/.git" ]]; then
    bad "fixture invalid: jj workspace unexpectedly has a .git"
  else
    ok "fixture: the jj workspace has no .git (the layout before jj 0.47)"
  fi

  out="$(gate "$W" 2>&1)"; rc=$?
  # The over-bound file must still be caught: enumeration working means the
  # gate FAILS here, and a silent empty enumeration would exit 0 instead.
  if [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/big.rs' <<<"$out"; then
    ok "the gate enumerates and fails on an over-bound file inside a jj workspace"
  else
    bad "gate should have caught big.rs in a jj workspace; rc=$rc out=$out"
  fi

  # The layout a deploy workspace gets from jj 0.47 on: .git is a file that
  # points at a worktree. The gate must enumerate there too.
  if [[ ${#jj_ws_flags[@]} -gt 0 ]]; then
    WC="$TMP/jj-workspace-colocated"
    ( cd "$P" && jj workspace add --colocate "$WC" >/dev/null 2>&1 )
    out="$(gate "$WC" 2>&1)"; rc=$?
    if [[ -f "$WC/.git" ]] && [[ $rc -ne 0 ]] && grep -q 'crates/demo/src/big.rs' <<<"$out"; then
      ok "the gate enumerates and fails on an over-bound file inside a colocated jj workspace"
    else
      bad "gate should have caught big.rs in a colocated jj workspace; rc=$rc out=$out"
    fi
  else
    echo "SKIP colocated jj workspace (this jj cannot colocate a workspace)"
  fi
else
  echo "SKIP jj workspace enumeration (jj not installed)"
fi

# ── 17. NEITHER git NOR jj — fail loudly, never silently pass ──────────────
# A tree the gate cannot enumerate must be an error. Exiting 0 on an empty
# enumeration would disarm the tripwire exactly where nobody would look.
R="$TMP/no-vcs"
mkdir -p "$R/scripts"
mkfile "$R" crates/demo/src/big.rs 11
mkbaseline "$R"
out="$(gate "$R" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qi 'enumerate' <<<"$out"; then
  ok "an un-enumerable tree fails with an explicit error"
else
  bad "expected an explicit enumeration error; rc=$rc out=$out"
fi

echo "----"
echo "source file size gate: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
