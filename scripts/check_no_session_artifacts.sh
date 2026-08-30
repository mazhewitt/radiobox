#!/usr/bin/env bash
# check_no_session_artifacts.sh — the tracked-session-artifact tripwire.
#
# Governing change: openspec/changes/remove-committed-bbc-profile/
#   Decision 3 — a small script failing if `git ls-files` matches
#   profile/session patterns. Same shape as the 800-line size tripwire:
#   cheap, offline, list-driven. gitleaks was rejected as heavier than one
#   grep needs (content-scanning SQLite cookie jars is noisy).
# Spec: resolver-packaging, "BBC session material is never tracked in version
#   control" — browser profiles, cookie stores, saved-login databases and
#   captured storage state SHALL NOT be tracked, enforced by an automated
#   guard run as part of `make test-local`.
#
# Why it exists: resolver/.bbc-profile/ — a live Chromium profile including
# Default/Cookies and Default/Login Data — sat tracked in git from 6005a453
# (2026-05-03) until the 2026-08-30 architecture-debt survey found it. Every
# clone held BBC ID session material.
#
# PREDICATE: for each TRACKED path P, FAIL if P matches any pattern below.
# Matching is on the path text only — nothing is opened, so this is instant
# and works on a bare checkout. Patterns are anchored (basename or path
# prefix), never bare substrings: `resolver/src/cookies.ts` must pass while
# `.../Default/Cookies` must fail.
#
# Accepting a new match is a deliberate one-line edit to PATTERNS below, in a
# reviewed diff. There is no environment-variable escape hatch.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

ROOT="$REPO_ROOT"
FILES_FROM=""

die() {
  echo "Error: $*" >&2
  exit 1
}

ok() {
  echo "✓ $*"
}

usage() {
  cat <<'EOF'
usage: check_no_session_artifacts.sh

  Fails when any tracked path looks like a browser profile or a captured
  session artifact (cookie jars, saved-login databases, bbc-storage-state).

Test affordances (used by scripts/tests/test_check_no_session_artifacts.sh):
  --root <dir>          run against a different tree
  --files-from <file>   read the tracked-path list from a file instead of
                        enumerating with git/jj
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --root)       ROOT="$(cd "$2" && pwd)"; shift 2 ;;
    --files-from) FILES_FROM="$2"; shift 2 ;;
    -h|--help)    usage; exit 0 ;;
    *) die "unknown argument: $1" ;;
  esac
done

# ── the pattern list ────────────────────────────────────────────────────────
# "<ERE>\t<what it catches>". Anchored deliberately; see the header.
PATTERNS=(
  '(^|/)\.bbc-profile/	Chromium user-data directory (.bbc-profile/)'
  '(^|/)Cookies$	Chromium cookie jar (Default/Cookies)'
  '(^|/)Login Data[^/]*$	Chromium saved-login database (Login Data*)'
  '\.pma$	Chromium profile page-map artifact (*.pma)'
  '^resolver/(.*/)?test_output[^/]*\.log$	stale resolver test output (resolver/test_output*.log)'
  '(^|/)bbc-storage-state[^/]*\.json$	captured BBC session state (bbc-storage-state*.json)'
)

cd "$ROOT"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# ── enumeration ─────────────────────────────────────────────────────────────
# TRACKED files only (`--cached`): an ignored working-tree copy of the profile
# is exactly the desired end state, so listing untracked files would fire on
# the fix itself.
#
# core.quotePath=false is load-bearing: with the default, git C-quotes a
# non-ASCII path and wraps it in literal double quotes, so it no longer
# matches the anchored patterns — silently exempting it forever.
#
# jj fallback: a jj WORKSPACE (`jj workspace add`) has .jj but no .git, git
# exits 128 there, and under `set -euo pipefail` that aborts the whole gate.
# CLAUDE.md requires prod deploys to run from exactly such a workspace.
#
# Neither available, or an empty list, is a hard error rather than a pass:
# enumerating nothing exits 0 and disarms the tripwire where nobody looks.
if [[ -n "$FILES_FROM" ]]; then
  [[ -f "$FILES_FROM" ]] || die "--files-from list not found: $FILES_FROM"
  cp "$FILES_FROM" "$WORK/raw"
elif git -c core.quotePath=false ls-files --cached > "$WORK/raw" 2>/dev/null; then
  :
elif command -v jj >/dev/null 2>&1 && jj file list > "$WORK/raw" 2>/dev/null; then
  :
else
  die "cannot enumerate tracked files under $ROOT: not a git repo, and no jj workspace either"
fi

# `sort -u`: during a conflicted merge `ls-files --cached` emits a path once
# per stage, which would otherwise triplicate every report line.
{ grep -v '^[[:space:]]*$' "$WORK/raw" || true; } | LC_ALL=C sort -u > "$WORK/paths"

tracked="$(awk 'END { print NR }' "$WORK/paths")"
[[ "$tracked" -gt 0 ]] || die "tracked-file list is empty — refusing to pass on an enumeration of nothing"

# ── matching ────────────────────────────────────────────────────────────────
found=0
for entry in "${PATTERNS[@]}"; do
  regex="${entry%%	*}"
  label="${entry#*	}"
  while IFS= read -r p; do
    [[ -n "$p" ]] || continue
    if [[ $found -eq 0 ]]; then
      echo "Tracked session artifacts found (see openspec/changes/remove-committed-bbc-profile/):" >&2
    fi
    found=$((found + 1))
    printf '  %s\n      matched pattern: %s   [%s]\n' "$p" "$regex" "$label" >&2
  done < <(LC_ALL=C grep -E "$regex" "$WORK/paths" || true)
done

if [[ $found -gt 0 ]]; then
  {
    echo
    echo "$found match(es) against browser-profile or session-artifact patterns."
    echo "Session material must never be tracked. Untrack it and ignore it:"
    echo "    git rm -r --cached <path>   # keeps your working-tree copy"
    echo "    # then add the path to .gitignore"
    echo "If a match is a false positive, edit PATTERNS in $0 in a reviewed diff."
  } >&2
  exit 1
fi

ok "no session artifacts among $tracked tracked paths (${#PATTERNS[@]} patterns)"
