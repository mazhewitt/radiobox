#!/usr/bin/env bash
# test_record_voice_session.sh — hardware-free proof of record_voice_session.sh
# (.scratch/family-voice-recognition-gap/01, Plan A item 1). ssh/scp are
# exported bash functions (not temp executables: macOS fresh-exec stall), so no
# host, PipeWire or XVF is touched.

# Deliberately no `-e`: cases assert non-zero exit codes.
set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REC="$SCRIPT_DIR/../record_voice_session.sh"

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }

LOG="$TMP/calls.log"
export LOG

# STUB_MODE: ok | fail-record | int-record | int-restart | fail-restart
#            | empty-wav | unreachable
# The functions run inside the recorder's own shell, so `$$` there is the
# recorder's PID: `kill -INT $$` is a real Ctrl-C delivered to the script.
ssh() {
  local cmd="${*: -1}"
  printf 'ssh %s\n' "$*" >> "$LOG"
  case "$cmd" in
    true)
      [[ "${STUB_MODE:-ok}" == unreachable ]] && return 255
      return 0 ;;
    *pw-record*)
      [[ "${STUB_MODE:-ok}" == fail-record ]] && return 1
      if [[ "${STUB_MODE:-ok}" == int-record || "${STUB_MODE:-ok}" == int-restart ]]; then
        kill -INT $$; return 130
      fi
      return 124 ;;  # timeout(1) ending the recording is the normal path
    *"systemctl start radiobox-wakeword"*)
      # A second Ctrl-C while the restart is in flight must not kill it.
      [[ "${STUB_MODE:-ok}" == int-restart ]] && kill -INT $$
      [[ "${STUB_MODE:-ok}" == fail-restart ]] && return 1
      printf 'restart-completed\n' >> "$LOG"
      return 0 ;;
  esac
  return 0
}
# scp writes a realistic WAV size (2 s of 16 kHz stereo s16 + header) unless
# STUB_MODE=empty-wav, which writes the 44-byte header pw-record leaves when it
# never links to kitchen_mic.
scp() {
  printf 'scp %s\n' "$*" >> "$LOG"
  local dest="${*: -1}" n=$((2 * 16000 * 2 * 2 + 44))
  [[ "${STUB_MODE:-ok}" == empty-wav ]] && n=44
  head -c "$n" /dev/zero > "$dest"
}
export -f ssh scp

run() {  # run the recorder with the standard test env
  : > "$LOG"
  RADIOBOX_PI_HOST=testhost \
  RADIOBOX_PI_SSH_USER=tester \
  RADIOBOX_VOICE_SESSIONS_DIR="$TMP/sessions" \
  RADIOBOX_VOICE_SESSION_DATE=2026-11-10 \
  bash "$REC" "$@"
}

line_of() { grep -n -- "$1" "$LOG" | head -1 | cut -d: -f1; }

# ── 1. happy path: stop → record → restart, output path from date+label ────
out="$(STUB_MODE=ok run kitchen-r1 1 2>&1)"; rc=$?
stop=$(line_of 'systemctl stop radiobox-wakeword.service')
recl=$(line_of 'pw-record')
start=$(line_of 'systemctl start radiobox-wakeword.service')
if [[ $rc -eq 0 && -n "$stop" && -n "$recl" && -n "$start" && $stop -lt $recl && $recl -lt $start ]]; then
  ok "success: stop wakeword -> record -> restart wakeword"
else
  bad "success ordering rc=$rc stop=$stop rec=$recl start=$start out=$out log=$(cat "$LOG")"
fi
if [[ -f "$TMP/sessions/2026-11-10-kitchen-r1/kitchen-r1.wav" ]]; then
  ok "WAV lands under <root>/<date>-<label>/"
else
  bad "expected $TMP/sessions/2026-11-10-kitchen-r1/kitchen-r1.wav; log=$(cat "$LOG")"
fi
if grep -q 'tester@testhost' "$LOG"; then ok "host and user are parameters"; else bad "host/user not used"; fi

# ── 2. capture is what the detector hears: PipeWire client on kitchen_mic ──
rl="$(grep 'pw-record' "$LOG")"
if grep -q -- 'podman exec radiobox-pipewire' <<<"$rl" \
   && grep -q -- '--target kitchen_mic' <<<"$rl" \
   && grep -q -- '--rate 16000' <<<"$rl" \
   && grep -q -- '--channels 2' <<<"$rl" \
   && grep -q -- '--format s16' <<<"$rl" \
   && grep -q -- 'timeout 60 ' <<<"$rl"; then
  ok "records 60 s of 16 kHz stereo s16 from kitchen_mic via the existing PipeWire"
else
  bad "record command wrong: $rl"
fi
if grep -Eq 'arecord|hw:CARD|record-raw|systemctl (start|restart) .*pipewire|wireplumber|pipewire &|^ssh .* pipewire$' "$LOG"; then
  bad "opened the device directly or started a PipeWire: $(cat "$LOG")"
else
  ok "never opens ALSA directly, never starts a second PipeWire"
fi

# ── 3. failed recording still restarts wakeword ────────────────────────────
out="$(STUB_MODE=fail-record run r2 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'systemctl start radiobox-wakeword.service' "$LOG"; then
  ok "failed recording exits non-zero and restarts wakeword (rc=$rc)"
else
  bad "fail-record rc=$rc log=$(cat "$LOG")"
fi

# ── 4. interrupt still restarts wakeword ───────────────────────────────────
out="$(STUB_MODE=int-record run r3 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'systemctl start radiobox-wakeword.service' "$LOG"; then
  ok "SIGINT during recording restarts wakeword (rc=$rc)"
else
  bad "int-record rc=$rc log=$(cat "$LOG")"
fi

# ── 5. missing label / bad duration refused before touching the host ──────
for args in "" "onlylabel" "bad/label 5" "lbl zero" "lbl 0"; do
  # shellcheck disable=SC2086
  out="$(STUB_MODE=ok run $args 2>&1)"; rc=$?
  if [[ $rc -ne 0 ]] && grep -qi usage <<<"$out" && ! grep -q systemctl "$LOG"; then
    ok "refused args '$args' with usage, wakeword untouched"
  else
    bad "args '$args' rc=$rc out=$out log=$(cat "$LOG")"
  fi
done

# ── 6. seconds form for short smoke runs ───────────────────────────────────
out="$(STUB_MODE=ok run smoke 10s 2>&1)"; rc=$?
if [[ $rc -eq 0 ]] && grep 'pw-record' "$LOG" | grep -q 'timeout 10 '; then
  ok "duration '10s' records 10 seconds"
else
  bad "10s rc=$rc log=$(cat "$LOG")"
fi

# ── 7. every ssh/scp has a bounded wait (marginal Pi WiFi) ─────────────────
out="$(STUB_MODE=ok run bounded 1 2>&1)"; rc=$?
unbounded="$(grep -E '^(ssh|scp) ' "$LOG" | grep -v -- '-o ConnectTimeout=' ; grep -E '^(ssh|scp) ' "$LOG" | grep -v -- '-o ServerAliveInterval=')"
if [[ $rc -eq 0 && -z "$unbounded" ]]; then
  ok "every ssh/scp call sets ConnectTimeout and ServerAliveInterval"
else
  bad "unbounded calls rc=$rc: $unbounded"
fi

# ── 8. second Ctrl-C during the restart cannot leave the box deaf ──────────
out="$(STUB_MODE=int-restart run r5 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'restart-completed' "$LOG"; then
  ok "second SIGINT during the restart: the restart still completes (rc=$rc)"
else
  bad "int-restart rc=$rc out=$out log=$(cat "$LOG")"
fi

# ── 9. failed restart is a failure, loudly ─────────────────────────────────
out="$(STUB_MODE=fail-restart run r6 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'start it by hand' <<<"$out"; then
  ok "failed wakeword restart exits non-zero with a warning (rc=$rc)"
else
  bad "fail-restart rc=$rc out=$out"
fi

# ── 10. header-only WAV (no audio captured) is refused ─────────────────────
out="$(STUB_MODE=empty-wav run r7 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q 'no audio captured' <<<"$out" \
   && ! grep -q '^Saved' <<<"$out" \
   && grep -q 'restart-completed' "$LOG"; then
  ok "header-only WAV refused, wakeword still restarted (rc=$rc)"
else
  bad "empty-wav rc=$rc out=$out"
fi

# ── 11. default output root is the user-writable turn-audit sessions dir ────
# (unreachable mode: the destination is announced, nothing is created)
out="$(STUB_MODE=unreachable RADIOBOX_PI_HOST=testhost RADIOBOX_VOICE_SESSION_DATE=2026-11-10 \
       RADIOBOX_VOICE_SESSIONS_DIR= bash "$REC" dflt 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && grep -q '/usr/local/var/radiobox/turn-audit/voice-sessions/2026-11-10-dflt/dflt.wav' <<<"$out"; then
  ok "default root is /usr/local/var/radiobox/turn-audit/voice-sessions"
else
  bad "default root rc=$rc out=$out"
fi

# ── 12. unreachable host: nothing stopped ──────────────────────────────────
out="$(STUB_MODE=unreachable run r4 1 2>&1)"; rc=$?
if [[ $rc -ne 0 ]] && ! grep -q systemctl "$LOG"; then
  ok "unreachable host refused, wakeword untouched"
else
  bad "unreachable rc=$rc log=$(cat "$LOG")"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[[ $fail -eq 0 ]]
