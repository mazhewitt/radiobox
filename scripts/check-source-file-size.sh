#!/usr/bin/env bash
# check-source-file-size.sh — the 800-line crossing tripwire.
#
# Governing issue: .scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md
#   Decision 2 item 2 — fire when a diff pushes a production source file from
#     under 800 lines to over 800. Pre-existing over-bound files are
#     grandfathered by scripts/source-file-size-baseline.txt.
#   Decision 3 — a grandfathered file ALSO fails once it grows more than +100
#     lines above its recorded baseline anchor. Crossing-only was safe while
#     bbc.rs and on_demand.rs were going to be decomposed; that was dropped as
#     a null result, so without the band bbc.rs could go 1830 -> 3000 exactly
#     as it went 883 -> 1699 — the regression this issue was opened for.
#
# PREDICATE, for each enumerated production source file F with L = its line count:
#   * F not in the baseline  -> FAIL if L > BOUND            (new crossing)
#   * F in the baseline at B -> FAIL if L > B + GROWTH_SLACK (unbounded regrowth)
# Both comparisons are strictly `>`: exactly 800 passes, 801 fails.
# Everything else passes. A grandfathered file below B - GROWTH_SLACK passes
# with a stale-high advisory, because a dead band that wide is how the gate
# gets gamed (move the inline test mod out, keep the old anchor).
#
# COUNTING skips spec-traceability tag lines (SPEC_TAG_RE below) and nothing
# else. It includes inline `#[cfg(test)]` blocks. That is deliberate, not a
# bug: it matches the issue's own audit command, is identical across
# .rs/.ts/.py, needs no parser, and the read cost applies to inline tests too.
# bbc.rs is 1830 lines with its first #[cfg(test)] at line 945.
# A final line with no trailing newline still counts as a line (see the
# enumeration block) — `wc -l` would miss it.
#
# There is no environment-variable escape hatch. The only way to accept a
# crossing is a diff to the baseline, because that diff is the visibility the
# issue asks for:
#
#     ./scripts/check-source-file-size.sh --update-baseline
#
# --update-baseline may only ADD new entries and RAISE entries that are
# CURRENTLY FAILING; an entry that passes keeps its anchor byte-for-byte.
# Without that, accepting an unrelated new file silently re-anchors every
# over-bound file to its current size, granting each a fresh +100 — an
# unbounded staircase, each step landing in a diff about something else. It
# may additionally LOWER stale-high entries and DROP entries whose file fell
# under the bound or vanished, both of which are strict tightenings.

set -euo pipefail

BOUND=800
# A whole-line `// spec: <capability>/<scenario-slug>` or `# spec: ...` tag,
# exactly as scripts/spec_trace.py writes and recognises it. These link a test
# to the OpenSpec scenario it proves; a tool writes them, one per linked test.
# They are NOT counted, so annotating inline tests cannot use up a file's
# growth band or trip the gate on a diff that changed no code. Nothing else is
# exempt: a comment that merely starts `spec:`, or a tag after code, counts.
SPEC_TAG_RE='^[[:space:]]*(//|#)[[:space:]]*spec:[[:space:]]*[a-z0-9-]+/[a-z0-9-]+[[:space:]]*$'
GROWTH_SLACK=100

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

ROOT="$REPO_ROOT"
BASELINE=""
UPDATE=0

die() {
  echo "Error: $*" >&2
  exit 1
}

ok() {
  echo "✓ $*"
}

usage() {
  cat <<'EOF'
usage: check-source-file-size.sh [--update-baseline]

  --update-baseline   accept the current sizes: add new crossings, raise
                      currently-failing anchors, lower stale-high anchors,
                      drop entries that fell under the bound or vanished.

Test affordances (used by scripts/tests/test_check_source_file_size.sh only):
  --root <dir>        run against a different tree
  --baseline <file>   use a different baseline file
  --bound <n>         override the 800-line bound
  --slack <n>         override the +100 growth band
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --update-baseline) UPDATE=1; shift ;;
    --root)     ROOT="$(cd "$2" && pwd)"; shift 2 ;;
    --baseline) BASELINE="$2"; shift 2 ;;
    --bound)    BOUND="$2"; shift 2 ;;
    --slack)    GROWTH_SLACK="$2"; shift 2 ;;
    -h|--help)  usage; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

[[ -n "$BASELINE" ]] || BASELINE="$ROOT/scripts/source-file-size-baseline.txt"

cd "$ROOT"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# ── enumeration ─────────────────────────────────────────────────────────────
# The VCS is used only as an ignore-aware `find`.
#
# git: --cached --others --exclude-standard = tracked files PLUS
# untracked-but-not-ignored ones, so a brand-new oversized file is seen before
# jj snapshots it, and target/, node_modules/, .venv/ and dist/ are excluded
# for free.
#
# core.quotePath=false is load-bearing: with the default (true), git C-quotes a
# non-ASCII path and wraps it in literal double quotes, which then fails the
# `[[ -f ]]` existence check below — silently exempting the file forever.
#
# jj fallback: a jj WORKSPACE (`jj workspace add`) has .jj but no .git, so git
# exits 128 there and, under `set -euo pipefail`, aborted this entire gate.
# CLAUDE.md requires prod deploys to run from exactly such a workspace, so
# `make test-local` could never pass in the one tree deploys must come from
# (hit 2026-08-30 deploying the wake VAD knob). `jj file list` covers it: jj
# snapshots the working copy on every command, so new files are included.
#
# Neither available is a hard error, never an empty list: silently enumerating
# nothing exits 0 and disarms the tripwire in the place least likely to be
# noticed.
if git -c core.quotePath=false ls-files --cached --others --exclude-standard -- \
      crates resolver satellite airplay tts tools > "$WORK/raw" 2>/dev/null; then
  :
elif command -v jj >/dev/null 2>&1 && jj file list > "$WORK/raw" 2>/dev/null; then
  :
else
  die "cannot enumerate source files under $ROOT: not a git repo, and no jj workspace either"
fi

# `sort -u` rather than `sort`: during a conflicted merge, `ls-files --cached`
# emits a path once per stage, which would otherwise triplicate every line.
{ grep -E '^(crates/[^/]+|resolver|satellite|airplay|tts|tools/[^/]+)/src/.*\.(rs|ts|py)$' "$WORK/raw" || true; } \
  | { grep -vE '/tests?/|(_tests?|\.test|\.spec)\.(rs|ts|py)$|/tests?\.rs$|\.d\.ts$|egg-info|__pycache__' || true; } \
  | LC_ALL=C sort -u > "$WORK/paths"

# Existence filter: --cached still lists a file deleted on disk but present in
# the index, and counting it would abort the whole gate with an
# unrelated-looking error.
#
# `awk END{print NR}` rather than `wc -l`: wc counts NEWLINE CHARACTERS, so a
# file whose last line has no trailing newline reads one short and an 801-line
# file slips under the 800 bound — a silent exemption of exactly the kind this
# gate exists to prevent. Python sources and hand-edited files routinely lack
# the trailing newline that rustfmt/prettier enforce.
#
# Spec-traceability tag lines (see SPEC_TAG_RE) are not counted: awk still
# sees a ragged last line as a record, so the no-trailing-newline rule holds.
: > "$WORK/counts"
while IFS= read -r p; do
  [[ -n "$p" && -f "$p" ]] || continue
  printf '%s\t%s\n' "$(awk -v tag="$SPEC_TAG_RE" '$0 !~ tag { n++ } END { print n + 0 }' "$p")" "$p" >> "$WORK/counts"
done < "$WORK/paths"

checked="$(wc -l < "$WORK/counts" | tr -d ' ')"

# ── baseline ────────────────────────────────────────────────────────────────
if [[ -f "$BASELINE" ]]; then
  cp "$BASELINE" "$WORK/baseline"
else
  : > "$WORK/baseline"
fi

# Fail closed on a malformed baseline: a botched merge must not disarm the gate.
awk -F'\t' -v bound="$BOUND" '
  /^[[:space:]]*(#|$)/ { next }
  NF != 2 || $1 !~ /^[0-9]+$/ || $2 == "" {
    printf "malformed baseline line %d: %s\n", FNR, $0 > "/dev/stderr"; bad = 1; next
  }
  ($1 + 0) <= bound {
    printf "baseline line %d records %s at %s, which is not over the %s-line bound — the file was decomposed, delete the entry\n", FNR, $2, $1, bound > "/dev/stderr"; bad = 1; next
  }
  seen[$2]++ {
    printf "duplicate baseline path on line %d: %s\n", FNR, $2 > "/dev/stderr"; bad = 1; next
  }
  END { exit (bad ? 1 : 0) }
' "$WORK/baseline" || die "invalid baseline: $BASELINE"

grandfathered="$(awk -F'\t' '/^[0-9]+\t/ { n++ } END { print n + 0 }' "$WORK/baseline")"

# ── predicate ───────────────────────────────────────────────────────────────
# Emits tab-separated verdict records: FAIL / NOTE / and the accept-path
# actions KEEP / ADD / RAISE / LOWER / DROP.
awk -F'\t' -v bound="$BOUND" -v slack="$GROWTH_SLACK" -v blf="$WORK/baseline" '
  FILENAME == blf {
    if ($0 ~ /^[[:space:]]*(#|$)/) next
    anchor[$2] = $1 + 0
    next
  }
  {
    lines = $1 + 0; path = $2
    if (path in anchor) {
      b = anchor[path]; delete anchor[path]
      if (lines > b + slack)      { printf "FAIL\t%d\t%s\tregrow\t%d\n", lines, path, b; printf "RAISE\t%d\t%s\n", lines, path }
      else if (lines <= bound)    { printf "STALE\t%d\t%s\t%d\n", lines, path, b; printf "DROP\t%d\t%s\n", lines, path }
      else if (lines < b - slack) { printf "STALE\t%d\t%s\t%d\n", lines, path, b; printf "LOWER\t%d\t%s\n", lines, path }
      else                        { printf "KEEP\t%d\t%s\n", b, path }
    } else if (lines > bound) {
      printf "FAIL\t%d\t%s\tnew\t0\n", lines, path
      printf "ADD\t%d\t%s\n", lines, path
    }
  }
  END { for (p in anchor) printf "DROP\t0\t%s\n", p }
' "$WORK/baseline" "$WORK/counts" > "$WORK/verdicts"

# ── report ──────────────────────────────────────────────────────────────────
awk -F'\t' -v bound="$BOUND" '$1 == "STALE" {
  printf "note: %s — baseline anchor %s is stale-high, file is now %s — re-baseline down\n", $3, $4, $2
}' "$WORK/verdicts"

if [[ "$UPDATE" -eq 1 ]]; then
  awk -F'\t' '$1 == "ADD"   { printf "adding %s at %s lines\n", $3, $2 }
              $1 == "RAISE" { printf "raising %s to %s lines\n", $3, $2 }
              $1 == "LOWER" { printf "lowering %s to %s lines\n", $3, $2 }
              $1 == "DROP"  { printf "dropping %s\n", $3 }' "$WORK/verdicts" >&2

  {
    if grep -q '^[[:space:]]*#' "$WORK/baseline"; then
      # Preserve the existing header verbatim.
      awk '/^[0-9]/ { exit } { print }' "$WORK/baseline"
    else
      cat <<EOF
# ${BOUND}-line crossing tripwire — grandfathered files.
# Governing issue: .scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md
#
# Format: <lines> TAB <repo-relative path>, LC_ALL=C sorted by path.
# <lines> is the line count at the moment the size was ACCEPTED — it is an
# anchor, not a current measurement. Inline #[cfg(test)] blocks are counted;
# that is deliberate (see check-source-file-size.sh's header).
#
# Rules enforced by scripts/check-source-file-size.sh:
#   * a file NOT listed here fails at  >${BOUND} lines               (new crossing)
#   * a file listed here fails at      >(<lines> + ${GROWTH_SLACK})  (regrowth)
#   * every <lines> value must itself be >${BOUND}; a smaller one means the file
#     was decomposed and the entry should be deleted
#
# Accept a change deliberately: ./scripts/check-source-file-size.sh --update-baseline
EOF
    fi
    awk -F'\t' '$1 == "KEEP" || $1 == "ADD" || $1 == "RAISE" || $1 == "LOWER" {
      printf "%s\t%s\n", $2, $3
    }' "$WORK/verdicts" | LC_ALL=C sort -t"$(printf '\t')" -k2
  } > "$WORK/new-baseline"

  mv "$WORK/new-baseline" "$BASELINE"
  ok "baseline updated: $BASELINE"
  exit 0
fi

if grep -q '^FAIL	' "$WORK/verdicts"; then
  awk -F'\t' -v bound="$BOUND" -v slack="$GROWTH_SLACK" '
    $1 == "FAIL" && $4 == "new"    { printf "%s\tFAIL %s — %s lines, over the %s-line bound (new crossing)\n", $2, $3, $2, bound }
    $1 == "FAIL" && $4 == "regrow" { printf "%s\tFAIL %s — %s lines, over its baseline anchor %s + %s growth band\n", $2, $3, $2, $5, slack }
  ' "$WORK/verdicts" | sort -rn | cut -f2- >&2
  cat >&2 <<EOF

A production source file crossed the ${BOUND}-line tripwire
(.scratch/archive/oversized-source-files/01-decompose-oversized-source-files.md).

Preferred fix: extract the seam you are working in as part of this diff
(shrink-on-touch). If the size is deliberate, accept it explicitly so it lands
as a reviewable one-line baseline diff:

    ./scripts/check-source-file-size.sh --update-baseline
EOF
  die "source file size tripwire"
fi

ok "source file size gate: $checked files checked, $grandfathered grandfathered (bound $BOUND, growth band +$GROWTH_SLACK)"
