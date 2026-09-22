#!/usr/bin/env bash
# check_whatsapp_vendor.sh — the vendored-WhatsApp-bridge drift tripwire.
#
# Governing issue: .scratch/whatsapp-bridge-stability/05 (decided 2026-09-21,
# option 3 — vendor the pinned upstream tree under deploy/whatsapp/upstream/).
#
# Why it exists: with the bridge source vendored, two things can drift
# silently and only surface at image-build time on the Pi:
#   1. the recorded upstream SHA (deploy/whatsapp/upstream.yml, which feeds
#      the image tag and the OCI revision label) no longer matches what
#      PROVENANCE.md says was vendored — an operator bumped the value without
#      re-vendoring, and the image is labelled with a commit it was not built
#      from;
#   2. the Radiobox patch no longer applies to the vendored tree — someone
#      re-vendored (or hand-edited) and did not re-check the patch.
#
# PREDICATE: FAIL unless (a) the 40-hex SHA in upstream.yml appears verbatim
# in PROVENANCE.md, and (b) `git apply --check` of every patches/*.patch
# succeeds against a throwaway COPY of the vendored tree (exactly what the
# Containerfile does, outside a git repository). The repository is never
# modified. Runs in well under a second.
set -euo pipefail

REPO_ROOT="${REPO_ROOT:-$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)}"
WA_DIR="${WA_DIR:-$REPO_ROOT/deploy/whatsapp}"

usage() {
  cat <<'USAGE'
usage: check_whatsapp_vendor.sh

Test affordances (used by scripts/tests/test_check_whatsapp_vendor.sh):
  WA_DIR=<dir>   check that deploy/whatsapp-shaped directory instead of the
                 repository's own.
USAGE
}
[[ "${1:-}" == "-h" || "${1:-}" == "--help" ]] && { usage; exit 0; }

fail() { echo "✗ whatsapp vendor gate: $*" >&2; exit 1; }

upstream_yml="$WA_DIR/upstream.yml"
provenance="$WA_DIR/upstream/PROVENANCE.md"
vendored="$WA_DIR/upstream/whatsapp-bridge"

[[ -f "$upstream_yml" ]] || fail "missing $upstream_yml"
[[ -f "$provenance" ]] || fail "missing $provenance"
[[ -d "$vendored" ]] || fail "missing vendored tree $vendored"

sha="$(grep -Eo 'whatsapp_bridge_commit_sha: *"?[0-9a-f]{40}' "$upstream_yml" | grep -Eo '[0-9a-f]{40}' | head -1 || true)"
[[ -n "$sha" ]] || fail "no 40-hex whatsapp_bridge_commit_sha in $upstream_yml"
grep -q "$sha" "$provenance" \
  || fail "upstream.yml pins $sha but $provenance does not mention it — re-vendor, don't just bump the value"

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cp -R "$vendored" "$tmp/whatsapp-bridge"
shopt -s nullglob
patches=("$WA_DIR"/patches/*.patch)
[[ ${#patches[@]} -gt 0 ]] || fail "no patches under $WA_DIR/patches"
for p in "${patches[@]}"; do
  (cd "$tmp" && git apply --check "$p") \
    || fail "$(basename "$p") no longer applies to the vendored tree — re-check the patch after re-vendoring"
done

echo "✓ whatsapp vendor gate: sha $sha recorded in PROVENANCE, ${#patches[@]} patch(es) apply cleanly"
