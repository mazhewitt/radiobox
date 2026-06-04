#!/usr/bin/env bash
# test_xvf_flash.sh — hardware-free proof of the xvf_flash.sh Safe-Mode gate
# (openspec xvf3800-48khz-audio-profile, task 5.5). Exercises the gate logic
# end-to-end via --dry-run: no XVF3800, no DFU, no xvf_host.

# NOTE: deliberately no `-e` — several cases assert NON-zero exit codes and
# capture `rc` manually; `set -e` would abort at the first expected failure.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
FLASH="$SCRIPT_DIR/../xvf_flash.sh"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass=0; fail=0
ok()   { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad()  { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

# ── fixtures ────────────────────────────────────────────────────────────────
ID16="$TMP/identity"          # the live identity the dry-run reads/mutates
cat > "$ID16" <<'EOF'
VERSION=2 0 6
BLD_MSG=ua-io16-sqr
BLD_REPO_HASH=4711e91ead2eaf956e1730a524ec8384e38569d3
EOF

RESTORE_BIN="$TMP/restore-16k.bin"; : > "$RESTORE_BIN"   # no .identity sidecar
FW48K="$TMP/fw48k.bin"; : > "$FW48K"
cat > "$FW48K.identity" <<'EOF'
VERSION=2 0 9
BLD_MSG=ua-io48-sqr
BLD_REPO_HASH=ffffffffffffffffffffffffffffffffffffffff
EOF

STATE="$TMP/state"

run() {  # run xvf_flash.sh with the standard dry-run env; capture rc + output
  XVF_FLASH_STATE_DIR="$STATE" \
  XVF_DRYRUN_IDENTITY_FILE="$ID16" \
  XVF_RESTORE_BIN="$RESTORE_BIN" \
  XVF_FW_48K="$FW48K" \
  bash "$FLASH" --dry-run "$@"
}

# ── 1. flash-48k with NO marker must be REFUSED ─────────────────────────────
out="$(run flash-48k 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'prove-recovery' <<<"$out"; then
  ok "flash-48k refused without a green recovery marker (rc=$rc, points at prove-recovery)"
else
  bad "flash-48k should refuse without a marker; rc=$rc out=$out"
fi

# marker dir must not contain a green marker yet
if ! ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "no green marker exists before prove-recovery"
else
  bad "unexpected green marker before prove-recovery"
fi

# ── 2. prove-recovery writes a green marker (round-trip returns same identity) ─
out="$(run prove-recovery 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] && ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "prove-recovery succeeded and wrote a green marker"
else
  bad "prove-recovery should write a green marker; rc=$rc out=$out"
fi

# ── 3. flash-48k WITH a valid marker is permitted ───────────────────────────
out="$(run flash-48k 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] && grep -q 'proceeding' <<<"$out"; then
  ok "flash-48k permitted once a matching green marker exists (rc=$rc)"
else
  bad "flash-48k should proceed with a valid marker; rc=$rc out=$out"
fi

# identity fixture should now reflect the 48k flash (sidecar applied)
if grep -q 'ua-io48-sqr' "$ID16"; then
  ok "dry-run flash mutated the identity fixture to the 48k build"
else
  bad "expected identity fixture to show ua-io48-sqr after flash-48k"
fi

# ── 4. a recovery round-trip that does NOT restore identity must NOT go green ─
# Fresh state + a restore bin whose .identity sidecar differs from the live id.
STATE="$TMP/state2"
cat > "$ID16" <<'EOF'
VERSION=2 0 6
BLD_MSG=ua-io16-sqr
BLD_REPO_HASH=4711e91ead2eaf956e1730a524ec8384e38569d3
EOF
cat > "$RESTORE_BIN.identity" <<'EOF'
VERSION=9 9 9
BLD_MSG=corrupt-restore
BLD_REPO_HASH=0000000000000000000000000000000000000000
EOF
out="$(run prove-recovery 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && ! ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "prove-recovery refuses to go green when the round-trip changes identity"
else
  bad "prove-recovery should fail + write no marker on identity mismatch; rc=$rc out=$out"
fi
rm -f "$RESTORE_BIN.identity"

# ── 5. prove-recovery refuses when the Factory DFU partition (backstop) is gone ─
STATE="$TMP/state3"
cat > "$ID16" <<'EOF'
VERSION=2 0 6
BLD_MSG=ua-io16-sqr
BLD_REPO_HASH=4711e91ead2eaf956e1730a524ec8384e38569d3
EOF
out="$(XVF_DRYRUN_FACTORY_PRESENT=0 run prove-recovery 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qiE 'factory' <<<"$out" && ! ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "prove-recovery refuses when the Factory DFU partition (recovery backstop) is absent"
else
  bad "prove-recovery should fail + write no marker when the Factory partition is missing; rc=$rc out=$out"
fi

echo "----"
echo "xvf_flash gate: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
