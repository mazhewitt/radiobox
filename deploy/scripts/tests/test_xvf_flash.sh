#!/usr/bin/env bash
# test_xvf_flash.sh — hardware-free proof of the xvf_flash.sh Safe-Mode gate
# (openspec xvf3800-48khz-audio-profile, task 5.5). Exercises the gate logic
# end-to-end via --dry-run: no XVF3800, no DFU, no xvf_host.

# NOTE: deliberately no `-e` — several cases assert NON-zero exit codes and
# capture `rc` manually; `set -e` would abort at the first expected failure.
# spec: xvf-audio-profile/recovery-proof-records-a-green-marker
# spec: xvf-audio-profile/48k-flash-blocked-until-recovery-proven
# spec: xvf-audio-profile/missing-factory-partition-blocks-the-proof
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

# ── 6. with the sha check live (dry-run seam), the green marker references the ─
#       unit serial + archived identity, and a later flash-48k proceeds
# A restore bin with real content; XVF_DRYRUN_EXPECTED_SHA256 turns the
# otherwise dry-run-skipped sha gate back on against the hash we name.
RESTORE_BIN="$TMP/restore-16k-staged.bin"
printf 'xvf3800 v2.0.6 ua-io16-sqr restore image\n' > "$RESTORE_BIN"
restore_sha="$({ sha256sum "$RESTORE_BIN" 2>/dev/null || shasum -a 256 "$RESTORE_BIN"; } | awk '{print $1}')"
cat > "$ID16" <<'EOF'
VERSION=2 0 6
BLD_MSG=ua-io16-sqr
BLD_REPO_HASH=4711e91ead2eaf956e1730a524ec8384e38569d3
SERIAL=XVF-UNIT-0042
EOF

# 6a. a drifted restore-bin hash blocks the proof: non-zero, no marker
STATE="$TMP/state5"
out="$(XVF_DRYRUN_EXPECTED_SHA256="$(printf '0%.0s' {1..64})" run prove-recovery 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'sha256 mismatch' <<<"$out" \
   && ! ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "prove-recovery refuses + writes no marker when the restore bin's sha256 drifts"
else
  bad "prove-recovery should fail on a restore-bin sha mismatch; rc=$rc out=$out"
fi

# 6b. the matching hash goes green
STATE="$TMP/state4"
out="$(XVF_DRYRUN_EXPECTED_SHA256="$restore_sha" run prove-recovery 2>&1)"; rc=$?
marker="$(ls "$STATE"/recovery-*.green 2>/dev/null | head -n 1)"
serial_fp="$(printf 'SERIAL=XVF-UNIT-0042' | { sha256sum 2>/dev/null || shasum -a 256; } | awk '{print $1}')"
if [[ $rc -eq 0 && -n "$marker" ]] \
   && [[ "$(basename "$marker")" == "recovery-$serial_fp.green" ]] \
   && grep -qx "FINGERPRINT=$serial_fp" "$marker" \
   && grep -qx 'SERIAL=XVF-UNIT-0042' "$marker" \
   && grep -qx 'VERSION=2 0 6' "$marker" \
   && grep -qx 'BLD_MSG=ua-io16-sqr' "$marker" \
   && grep -qx 'FACTORY_PARTITION=present' "$marker"; then
  ok "sha-verified prove-recovery: green marker names the unit serial fingerprint + archived VERSION/BLD_MSG/SERIAL"
else
  bad "green marker should reference serial + archived identity; rc=$rc marker=$marker out=$out"
fi
out="$(run flash-48k 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] && grep -q 'proceeding' <<<"$out"; then
  ok "flash-48k proceeds for the same serial-identified unit after prove-recovery"
else
  bad "flash-48k should proceed for the proven serial unit; rc=$rc out=$out"
fi

# ── 7. flash-48k with no marker for the connected unit: non-zero, nothing ──
#       written (identity untouched although the 48k bin carries a sidecar
#       that a dry-run flash would copy in), and points at prove-recovery
STATE="$TMP/state6"
cat > "$ID16" <<'EOF'
VERSION=2 0 6
BLD_MSG=ua-io16-sqr
BLD_REPO_HASH=4711e91ead2eaf956e1730a524ec8384e38569d3
EOF
id_before="$(cat "$ID16")"
out="$(run flash-48k 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'prove-recovery' <<<"$out" \
   && ! grep -q 'would dfu-util' <<<"$out" \
   && [[ "$(cat "$ID16")" == "$id_before" ]]; then
  ok "flash-48k without a marker exits non-zero, writes no firmware (identity unchanged) and says run prove-recovery"
else
  bad "flash-48k without a marker must write nothing; rc=$rc identity=$(cat "$ID16") out=$out"
fi

# ── 8. missing Factory partition: prove-recovery exits non-zero, flashes ─────
#       nothing (identity untouched although the restore bin carries a
#       sidecar), records no green marker, and warns the backstop is missing
STATE="$TMP/state7"
cat > "$RESTORE_BIN.identity" <<'EOF'
VERSION=1 1 1
BLD_MSG=would-have-been-flashed
BLD_REPO_HASH=1111111111111111111111111111111111111111
EOF
id_before="$(cat "$ID16")"
out="$(XVF_DRYRUN_FACTORY_PRESENT=0 run prove-recovery 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'RECOVERY BACKSTOP MISSING' <<<"$out" \
   && ! grep -q 'would dfu-util' <<<"$out" \
   && [[ "$(cat "$ID16")" == "$id_before" ]] \
   && ! ls "$STATE"/recovery-*.green >/dev/null 2>&1; then
  ok "missing Factory partition: prove-recovery non-zero, no firmware written, no marker, warns RECOVERY BACKSTOP MISSING"
else
  bad "missing Factory partition must block the proof without writing; rc=$rc identity=$(cat "$ID16") out=$out"
fi
rm -f "$RESTORE_BIN.identity"

echo "----"
echo "xvf_flash gate: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
