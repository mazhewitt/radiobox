#!/usr/bin/env bash
# Self-test for scripts/check_whatsapp_vendor.sh: the real tree passes; a
# bumped-but-not-re-vendored SHA fails; a vendored tree the patch no longer
# fits fails. Uses WA_DIR to point the gate at throwaway copies.
set -uo pipefail
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
GATE="$REPO_ROOT/scripts/check_whatsapp_vendor.sh"
pass=0; failn=0
ok()  { echo "PASS $*"; pass=$((pass+1)); }
bad() { echo "FAIL $*"; failn=$((failn+1)); }

if out="$(bash "$GATE" 2>&1)"; then ok "the real deploy/whatsapp tree passes: $out"; else bad "real tree should pass; out=$out"; fi

work="$(mktemp -d)"; trap 'rm -rf "$work"' EXIT
cp -R "$REPO_ROOT/deploy/whatsapp" "$work/wa-sha"
sed -i.bak -E 's/[0-9a-f]{40}/0000000000000000000000000000000000000000/' "$work/wa-sha/upstream.yml"
if out="$(WA_DIR="$work/wa-sha" bash "$GATE" 2>&1)"; then bad "a bumped SHA with no re-vendor must fail; out=$out"
elif grep -q "does not mention it" <<<"$out"; then ok "a SHA bump without re-vendoring fails with the re-vendor hint"
else bad "wrong failure reason for SHA drift: $out"; fi

cp -R "$REPO_ROOT/deploy/whatsapp" "$work/wa-patch"
# Break the patch's anchor: rewrite the hunk context the patch depends on.
target="$(grep -Eo '^\+\+\+ b/[^ ]+' "$work/wa-patch/patches/0001-radiobox-hooks.patch" | head -1 | sed 's|^+++ b/||')"
[[ -n "$target" ]] && echo "// drifted" > "$work/wa-patch/upstream/$target"
if out="$(WA_DIR="$work/wa-patch" bash "$GATE" 2>&1)"; then bad "a vendored tree the patch cannot apply to must fail; out=$out"
elif grep -q "no longer applies" <<<"$out"; then ok "patch drift against the vendored tree fails loud"
else bad "wrong failure reason for patch drift: $out"; fi

echo "----"
echo "whatsapp vendor gate: $pass passed, $failn failed"
[[ $failn -eq 0 ]]
