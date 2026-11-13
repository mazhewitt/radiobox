#!/usr/bin/env bash
# PipeWire engine-stall pre-probe (.scratch/vm-test-suite-gaps/03 unit 1).
#
# The engine healthcheck (`pw-cli info 0`) stays green through a wedge, and
# a wedged engine then surfaces as two code-looking reds (Z7 /speak, ZW6
# wakeword round-trip). This lib plays ~0.3 s of SILENCE through pw-play
# inside radiobox-piper first; a hang (timeout 124) is named as an engine
# stall, diagnostics are captured BEFORE anything restarts, and Z7/ZW6 are
# skipped. It never restarts anything: on the Pi and for `verify` alone it
# only names the failure. The dev-VM heal (unit 2) lives in test-all.sh and
# reuses pipewire_silent_play_rc / pipewire_stall_capture.
#
# Function-only. The remote runner is ${PIPEWIRE_RUN_ROOT:-run_remote_root}
# (verify.sh) so test-all.sh can pass selfheal_run_root. The caller supplies
# probe_pass / probe_fail and verify_manifest_has_unit (deploy/lib/remote.sh).

PIPEWIRE_DIAG_DIR="${PIPEWIRE_DIAG_DIR:-/var/lib/radiobox/diag}"

# The in-container script. The container's /bin/sh is dash: POSIX only — no
# $'...', no \x escapes, no single quotes (the caller wraps it in them).
# 44-byte RIFF/WAVE header (PCM, mono, 48 kHz, 16-bit, 28800 data bytes =
# 0.3 s) from printf octal escapes, then the silent samples from /dev/zero.
# The WAV lives in the container's own /tmp, never the host's.
# shellcheck disable=SC2016  # expands in the container, not here
pipewire_silent_probe_inner() {
  printf '%s' 'f=/tmp/radiobox-pwprobe.$$.wav; { printf "RIFF\244\160\000\000WAVEfmt \020\000\000\000\001\000\001\000\200\273\000\000\000\167\001\000\002\000\020\000data\200\160\000\000"; head -c 28800 /dev/zero; } > "$f" || exit 3; timeout -k 2 5 pw-play "$f"; rc=$?; rm -f "$f"; exit $rc'
}

# Sets PIPEWIRE_PROBE_RC to the probe's exit code (0 ok, 124 stall). Both
# levels are bounded with a kill fallback: pw-play in the container (5 s) and
# the host-side `podman exec` (15 s), so a wedged engine or a hung exec reads
# as 124 instead of hanging verify. Returns 1 when the probe produced no result
# (the runner failed, or no marker): that must never read as healthy or as a
# stall, even if a marker line made it out before the runner failed.
pipewire_silent_play_rc() {
  local runner="${PIPEWIRE_RUN_ROOT:-run_remote_root}" out rc
  PIPEWIRE_PROBE_RC=""
  out="$("$runner" "timeout -k 2 15 podman exec radiobox-piper sh -c '$(pipewire_silent_probe_inner)'; echo \"pwprobe rc=\$?\"" 2>/dev/null)"
  rc=$?
  [[ "$rc" == 0 && "$out" =~ pwprobe\ rc=([0-9]+) ]] || return 1
  PIPEWIRE_PROBE_RC="${BASH_REMATCH[1]}"
}

# Read-only capture of the wedged engine's state; every call is bounded so a
# hung engine cannot hang the capture. Sets PIPEWIRE_DIAG_PATH.
pipewire_stall_capture() {
  local runner="${PIPEWIRE_RUN_ROOT:-run_remote_root}" out
  PIPEWIRE_DIAG_PATH=""
  out="$("$runner" "d='${PIPEWIRE_DIAG_DIR}'; mkdir -p \"\$d\" || exit 1; f=\"\$d/pipewire-stall-\$(date -u +%Y%m%dT%H%M%SZ).txt\"; {
echo '== pw-cli ls Node'; timeout 10 podman exec radiobox-pipewire pw-cli ls Node 2>&1; echo \"rc=\$?\"
echo '== pw-dump'; timeout 15 podman exec radiobox-pipewire pw-dump 2>&1; echo \"rc=\$?\"
echo '== journalctl radiobox-pipewire (last 300)'; timeout 10 journalctl -u radiobox-pipewire.service -n 300 --no-pager 2>&1; echo \"rc=\$?\"
echo '== podman logs radiobox-pipewire (last 300)'; timeout 10 podman logs --tail 300 radiobox-pipewire 2>&1; echo \"rc=\$?\"
echo '== podman ps'; timeout 10 podman ps --format '{{.Names}}\t{{.Status}}\t{{.RunningFor}}' 2>&1; echo \"rc=\$?\"
} > \"\$f\"; echo \"diag=\$f\"" 2>/dev/null)" || true
  [[ "$out" =~ diag=([^[:space:]]+) ]] || return 1
  PIPEWIRE_DIAG_PATH="${BASH_REMATCH[1]}"
}

_pipewire_engine_present() {
  verify_manifest_has_unit radiobox-pipewire
}

# Probe PW0. Sets PIPEWIRE_ENGINE_STALL=1 only on a real stall: 124 (a bound
# expired) or 137 (timeout -k had to SIGKILL what ignored SIGTERM).
pipewire_stall_preprobe() {
  PIPEWIRE_ENGINE_STALL=0
  if ! _pipewire_engine_present; then
    probe_pass "Probe PW0: skipped — radiobox-pipewire is not in this host's manifest"
    return 0
  fi
  if ! pipewire_silent_play_rc; then
    probe_fail "Probe PW0: silent pw-play probe got no result (transport failure) — engine state unknown"
    return 0
  fi
  case "$PIPEWIRE_PROBE_RC" in
    0) probe_pass "Probe PW0: silent pw-play through the PipeWire engine completed" ;;
    124|137)
      PIPEWIRE_ENGINE_STALL=1
      if pipewire_stall_capture; then
        probe_fail "✗ PipeWire engine stall (environment, not code) — diagnostics: ${PIPEWIRE_DIAG_PATH}"
      else
        probe_fail "✗ PipeWire engine stall (environment, not code) — diagnostics: capture failed (${PIPEWIRE_DIAG_DIR} not writable?)"
      fi
      ;;
    *) probe_fail "Probe PW0: silent pw-play probe failed (rc=${PIPEWIRE_PROBE_RC}) — check: podman logs radiobox-piper" ;;
  esac
}

# Z7 / ZW6: `pipewire_stall_skip Z7 && return 0` — one named red, not three.
pipewire_stall_skip() {
  [[ "${PIPEWIRE_ENGINE_STALL:-0}" == 1 ]] || return 1
  probe_pass "Probe $1: skipped — engine stall"
}
