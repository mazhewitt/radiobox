#!/usr/bin/env bash
# test_check_single_quadlet_source.sh — hardware-free proof of the single-
# Quadlet-source tripwire (openspec change remove-stale-satellite-quadlets,
# Decision 4; container-self-healing delta "A second Quadlet source tree fails
# the offline gate"). Exercises scripts/check_single_quadlet_source.sh against
# throwaway tracked-file LISTS via --files-from, so no fixture git repo is
# needed, plus one self-check against the real working tree.
#
# Same shape as scripts/tests/test_check_no_session_artifacts.sh.

# NOTE: deliberately no `-e` — several cases assert NON-zero exit codes and
# capture `rc` manually; `set -e` would abort at the first expected failure.
# spec: container-self-healing/a-second-quadlet-source-tree-fails-the-offline-gate
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
GATE="$REPO_ROOT/scripts/check_single_quadlet_source.sh"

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

TEMPLATES="deploy/ansible/roles/quadlet_install/templates"

# A realistic clean tracked-file list: ordinary sources plus the canonical
# Quadlet templates (all three unit kinds, all with the .j2 suffix). Every
# failing case below differs from this by exactly one added line.
CLEAN=(
  "resolver/src/index.ts"
  "crates/orchestrator/src/main.rs"
  "satellite/src/wake.py"
  "deploy/test-all.sh"
  "$TEMPLATES/radiobox-resolver.container.j2"
  "$TEMPLATES/radiobox-wakeword.container.j2"
  "$TEMPLATES/radiobox-zone-state.volume.j2"
  "$TEMPLATES/radiobox-bbc.network.j2"
)

# ── 1. the exact shape this change deletes FAILS, naming the path ──────────
L="$(mklist stale "${CLEAN[@]}" "deploy/satellite/quadlets/foo.container")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -qF 'deploy/satellite/quadlets/foo.container' <<<"$out"; then
  ok "a tracked .container outside the template dir fails the gate, naming the path"
else
  bad "expected deploy/satellite/quadlets/foo.container to fail; rc=$rc out=$out"
fi
if grep -qF 'quadlet_install/templates/' <<<"$out"; then
  ok "the failure states that quadlet_install/templates/ is the only Quadlet source"
else
  bad "failure should name the canonical source dir; out=$out"
fi

# ── 2. every unit kind is caught, with or without a .j2 suffix ─────────────
# A "convenient local copy" can be a template too — the suffix is not what
# makes the template dir canonical, the role reading it is.
for p in "deploy/satellite/quadlets/foo.volume" \
         "deploy/satellite/quadlets/foo.network" \
         "deploy/satellite/foo.container.j2" \
         "deploy/ansible/roles/other_role/templates/foo.container.j2" \
         "foo.container"; do
  L="$(mklist "kind-$RANDOM" "${CLEAN[@]}" "$p")"
  out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
  if [[ $rc -ne 0 ]] && grep -qF "$p" <<<"$out"; then
    ok "a tracked '$p' fails regardless of directory or .j2 suffix"
  else
    bad "expected '$p' to fail; rc=$rc out=$out"
  fi
done

# ── 3. every offender is reported, not just the first ──────────────────────
L="$(mklist multi "${CLEAN[@]}" \
      "deploy/satellite/quadlets/a.container" \
      "deploy/satellite/quadlets/b.container" \
      "sidecar/c.volume")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] \
   && grep -qF 'deploy/satellite/quadlets/a.container' <<<"$out" \
   && grep -qF 'deploy/satellite/quadlets/b.container' <<<"$out" \
   && grep -qF 'sidecar/c.volume' <<<"$out"; then
  ok "all three offenders are named in one run"
else
  bad "expected all three offenders named; rc=$rc out=$out"
fi

# ── 4. a list holding only the canonical templates PASSES ──────────────────
L="$(mklist clean "${CLEAN[@]}")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "a tracked-file list whose only Quadlet units are under the template dir passes"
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

# ── 5. near-miss names must NOT fire (extension match, not substring) ──────
L="$(mklist near-miss "${CLEAN[@]}" \
      "docs/containers.md" \
      "deploy/satellite/quadlets.md" \
      "resolver/src/network.ts" \
      "crates/common/src/volume.rs" \
      "deploy/satellite/README.container.notes" \
      "scripts/check_single_quadlet_source.sh")"
out="$(bash "$GATE" --files-from "$L" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "paths that merely contain a unit-kind word do not trip the gate"
else
  bad "near-miss names should pass; rc=$rc out=$out"
fi

# ── 6. an empty/missing list is an ERROR, never a silent pass ──────────────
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

# ── 7. REAL-REPO SELF-CHECK ────────────────────────────────────────────────
# The whole point of the change: the real tree must have exactly one Quadlet
# source tree, and the default enumeration must actually see real files.
out="$(cd "$REPO_ROOT" && bash "$GATE" 2>&1)"; rc=$?
if [[ $rc -eq 0 ]]; then
  ok "the real working tree carries no Quadlet unit outside quadlet_install/templates/"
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
echo "single quadlet source gate: $pass passed, $fail failed"
[[ $fail -eq 0 ]]
