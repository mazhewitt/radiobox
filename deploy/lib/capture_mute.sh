# shellcheck shell=bash
#
# Mute the guest's capture source for deploy/test-all.sh's VM e2e block
# (.scratch/vm-test-suite-gaps/04 unit 1). A live wake from the room (the
# Studio headset is passed through to the VM) otherwise supersedes the fixture
# turn under test. The e2e legs post their own WAVs to /listen, so none of
# them reads the live mic. Sourcing defines functions only.
#
# wpctl runs inside the radiobox-pipewire container; the source's node id is
# resolved by NAME on every call (ids are not stable across engine restarts).
# Proven on radiobox-vm 2026-11-12: `wpctl set-mute <id> 1` silences the
# source for a stream consumer (pw-record peak 6 -> 0), so volume 0 is not
# needed.
#
# Overridable (a test exports its stub first):
#   capture_run_root <cmd>   (default: bounded ssh + sudo, like run_remote_root)

CAPTURE_SOURCE_NAME="${CAPTURE_SOURCE_NAME:-kitchen_mic}"
CAPTURE_SSH_TIMEOUT_S="${CAPTURE_SSH_TIMEOUT_S:-30}"
CAPTURE_MUTE_ARMED=0

declare -F capture_run_root >/dev/null || capture_run_root() {
  local t=()
  if command -v timeout >/dev/null 2>&1; then t=(timeout "$CAPTURE_SSH_TIMEOUT_S")
  elif command -v gtimeout >/dev/null 2>&1; then t=(gtimeout "$CAPTURE_SSH_TIMEOUT_S"); fi
  "${t[@]}" ssh -o ConnectTimeout=10 -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=3 \
    -p "$VM_PORT" "$(remote_target)" "sudo bash -lc $(printf '%q' "$1")"
}

_capture_wpctl() { capture_run_root "podman exec radiobox-pipewire wpctl $*"; }

# capture_source_id: print the id of the Audio Sources entry named
# $CAPTURE_SOURCE_NAME. Only `N. <name>` under "Sources:" counts, so stream
# links such as `input_FL < kitchen_mic:capture_FL` never match. The
# verification role's "Check kitchen_mic capture source is not muted" carries
# the same awk program (pinned equal by scripts/tests/test_capture_mute.sh).
capture_source_id() {
  local id
  id="$(_capture_wpctl status | awk -v n="$CAPTURE_SOURCE_NAME" '
    /Sources:/ { s = 1; next }
    /(Sinks|Filters|Streams|Devices|Video|Settings|Default Configured).*:/ { s = 0 }
    s {
      for (i = 1; i < NF; i++)
        if ($i ~ /^[0-9]+\.$/ && $(i + 1) == n) { sub(/\.$/, "", $i); print $i; exit }
    }')"
  [ -n "$id" ] || return 1
  printf '%s\n' "$id"
}

# capture_is_muted: 0 = muted, 1 = not muted, 2 = could not tell.
capture_is_muted() {
  local id out
  id="$(capture_source_id)" || return 2
  out="$(_capture_wpctl get-volume "$id")" || return 2
  case "$out" in
    *MUTED*) return 0 ;;
    *Volume:*) return 1 ;;
  esac
  return 2
}

capture_mute() {
  local id
  id="$(capture_source_id)" || { echo "✗ VM capture source '$CAPTURE_SOURCE_NAME' not found; cannot mute it for the e2e block" >&2; return 1; }
  CAPTURE_MUTE_ARMED=1
  _capture_wpctl set-mute "$id" 1 || { echo "✗ could not mute VM capture source '$CAPTURE_SOURCE_NAME'" >&2; return 1; }
  capture_is_muted || { echo "✗ VM capture source '$CAPTURE_SOURCE_NAME' did not read back muted" >&2; return 1; }
}

# capture_unmute: no-op unless a mute was armed; never fails the caller (the
# assert is capture_assert_unmuted).
capture_unmute() {
  [ "$CAPTURE_MUTE_ARMED" = 1 ] || return 0
  local id
  id="$(capture_source_id)" || return 0
  _capture_wpctl set-mute "$id" 0 >/dev/null 2>&1 || true
  return 0
}

capture_assert_unmuted() {
  local r=0
  capture_is_muted || r=$?
  case $r in
    1) CAPTURE_MUTE_ARMED=0; return 0 ;;
    0) echo "✗ VM capture left muted ('$CAPTURE_SOURCE_NAME'): run wpctl set-mute <id> 0 in radiobox-pipewire" >&2 ;;
    *) echo "✗ VM capture left muted? could not read '$CAPTURE_SOURCE_NAME' state after the e2e block" >&2 ;;
  esac
  return 1
}

# capture_restore_on_exit: for the caller's EXIT trap. When a mute was armed
# and not yet cleared, unmute and assert; returns 1 when the source is still
# muted (or unreadable) so the trap can turn the run red.
capture_restore_on_exit() {
  [ "$CAPTURE_MUTE_ARMED" = 1 ] || return 0
  capture_unmute
  capture_assert_unmuted
}
