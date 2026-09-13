#!/usr/bin/env bash
# check_single_quadlet_source.sh — the one-Quadlet-source-tree tripwire.
#
# Governing change: openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/
#   Decision 4 — mirror the session-artifact tripwire: a cheap `make
#   test-local` guard that fails when a known bad shape reappears.
# Spec: container-self-healing, "Restart-storm guard knobs are honoured from
#   the [Unit] section" — each first-party Quadlet SHALL have exactly one
#   source file in the repository, under
#   deploy/ansible/roles/quadlet_install/templates/.
#
# Why it exists: deploy/satellite/quadlets/ held six `.container` files that
# nothing read from Slice 5 (when the Ansible templates became canonical)
# until 2026-09-13. Each opened with "# Source of truth: <its own path>", so
# an edit made there shipped nothing and raised no error. That landmine was
# recorded in CLAUDE.md and in agent memory before anyone deleted the files;
# this guard is what stops a "convenient local copy" coming back.
#
# PREDICATE: for each TRACKED path P, FAIL if P ends in .container, .volume
# or .network (with or without a trailing .j2) and P is not under
# deploy/ansible/roles/quadlet_install/templates/. Matching is on the path
# text only — nothing is opened, so this is instant and works on a bare
# checkout.
#
# Accepting a new location is a deliberate one-line edit to CANONICAL_DIR
# below, in a reviewed diff. There is no environment-variable escape hatch.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

ROOT="$REPO_ROOT"
FILES_FROM=""

CANONICAL_DIR="deploy/ansible/roles/quadlet_install/templates/"
UNIT_RE='\.(container|volume|network)(\.j2)?$'

die() {
  echo "Error: $*" >&2
  exit 1
}

ok() {
  echo "✓ $*"
}

usage() {
  cat <<'EOF'
usage: check_single_quadlet_source.sh

  Fails when any tracked *.container, *.volume or *.network file (with or
  without a .j2 suffix) lives outside deploy/ansible/roles/quadlet_install/
  templates/ — the only Quadlet source tree.

Test affordances (used by scripts/tests/test_check_single_quadlet_source.sh):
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

cd "$ROOT"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# ── enumeration ─────────────────────────────────────────────────────────────
# TRACKED files only (`--cached`); same enumeration and the same reasons as
# scripts/check_no_session_artifacts.sh: core.quotePath=false so a non-ASCII
# path is not C-quoted out of the match, a jj-workspace fallback because prod
# deploys run from one, and "nothing enumerated" is an error rather than a
# pass — enumerating nothing exits 0 and disarms the tripwire where nobody
# looks.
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

{ grep -v '^[[:space:]]*$' "$WORK/raw" || true; } | LC_ALL=C sort -u > "$WORK/paths"

tracked="$(awk 'END { print NR }' "$WORK/paths")"
[[ "$tracked" -gt 0 ]] || die "tracked-file list is empty — refusing to pass on an enumeration of nothing"

# ── matching ────────────────────────────────────────────────────────────────
found=0
while IFS= read -r p; do
  [[ -n "$p" ]] || continue
  case "$p" in
    "$CANONICAL_DIR"*) continue ;;
  esac
  if [[ $found -eq 0 ]]; then
    echo "Quadlet unit files found outside the canonical source tree (see openspec/changes/archive/2026-09-13-remove-stale-satellite-quadlets/):" >&2
  fi
  found=$((found + 1))
  printf '  %s\n' "$p" >&2
done < <(LC_ALL=C grep -E "$UNIT_RE" "$WORK/paths" || true)

if [[ $found -gt 0 ]]; then
  {
    echo
    echo "$found Quadlet unit file(s) outside $CANONICAL_DIR."
    echo "quadlet_install/templates/ is the only Quadlet source: the quadlet_install"
    echo "role renders the deployed units from those templates on every deploy, and"
    echo "nothing reads a copy kept anywhere else — an edit there ships nothing."
    echo "Move the unit into $CANONICAL_DIR as a .j2 template, or delete it."
    echo "If a new location is genuinely canonical, edit CANONICAL_DIR in $0 in a reviewed diff."
  } >&2
  exit 1
fi

units="$(LC_ALL=C grep -cE "$UNIT_RE" "$WORK/paths" || true)"
ok "all ${units:-0} tracked Quadlet unit files live under $CANONICAL_DIR ($tracked tracked paths inspected)"
