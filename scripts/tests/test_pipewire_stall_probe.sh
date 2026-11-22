#!/usr/bin/env bash
# Guard for .scratch/vm-test-suite-gaps/03 unit 1: the silent pw-play
# pre-probe (deploy/lib/pipewire_stall.sh) names a PipeWire engine stall,
# captures diagnostics BEFORE anything restarts, and skips Z7/ZW6.
#
# The in-container payload is really executed by dash (the piper image's
# /bin/sh) — only `timeout` (which wraps pw-play) is stubbed in it, so a
# bash-only quote or a malformed WAV goes red. Host-side podman / timeout /
# journalctl are exported bash functions (no temp executables: macOS
# fresh-exec stall). Cannot prove the real pw-play or /var/lib/radiobox perms:
# that is the human VM drill (podman pause radiobox-pipewire; make verify-vm).
# shellcheck disable=SC2016,SC2034,SC2329,SC2089,SC2090,SC2097,SC2098,SC2012  # eval-ed strings, literal dash prelude, stubs called indirectly
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$here/../.."
lib="$repo/deploy/lib/pipewire_stall.sh"
verify="$repo/deploy/satellite/verify.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

root="$(mktemp -d)"; trap 'rm -rf "$root"' EXIT
DASH="$(command -v dash || echo /bin/sh)"; export DASH

# Prelude for the dash-executed payload: `timeout` is the only stub; it stands
# in for the bounded pw-play (PLAY_RC=124 = engine stall) and keeps a copy of
# the WAV it was handed.
PRELUDE='timeout() { echo "pwplay-timeout $*" >> "$G/calls"; [ "$1" = -k ] && shift 2; [ "$2" = pw-play ] || return 97; [ -r "$3" ] && cp "$3" "$G/played.wav"; return "${PLAY_RC:-0}"; }'
export PRELUDE

podman() {
  case "$*" in
    "exec radiobox-piper sh -c "*)
      if [ "${HANG_EXEC:-0}" = 1 ] && [ "${IN_TIMEOUT:-0}" != 1 ]; then
        echo "UNBOUNDED piper exec" >> "$G/calls"; return 99   # would hang forever
      fi
      shift 4; "$DASH" -c "$PRELUDE
$1";;
    "exec radiobox-pipewire pw-cli ls Node") echo "id 42, type PipeWire:Interface:Node";;
    "exec radiobox-pipewire pw-dump")
      if [ "${HANG_PWDUMP:-0}" = 1 ] && [ "${IN_TIMEOUT:-0}" != 1 ]; then
        echo "UNBOUNDED pw-dump" >> "$G/calls"; return 99   # would hang forever
      fi
      echo '[{"id":0}]';;
    "logs --tail 300 radiobox-pipewire") echo "pipewire log line";;
    "ps --format "*) echo "radiobox-pipewire	Up 3 days	3 days ago";;
    restart*|*" restart "*) echo "RESTART $*" >> "$G/calls";;
    *) echo "podman unexpected: $*" >> "$G/calls"; return 9;;
  esac
}
timeout() {  # host-side bound: records it; HANG_PWDUMP / HANG_EXEC make it expire
  echo "timeout $*" >> "$G/calls"
  case "$*" in *pw-dump*) [ "${HANG_PWDUMP:-0}" = 1 ] && return 124;; esac
  case "$*" in *"podman exec radiobox-piper "*) [ "${HANG_EXEC:-0}" = 1 ] && return 124;; esac
  [ "$1" = -k ] && shift 2
  shift; IN_TIMEOUT=1 "$@"
}
journalctl() { echo "journal line"; }
systemctl() { echo "RESTART systemctl $*" >> "$G/calls"; }
export -f podman timeout journalctl systemctl

# The REAL Z7 / ZW6 wrappers (verify.sh cannot be sourced: it probes at load).
extract_fn() { awk -v n="$1() {" '$0 == n {p=1} p {print} p && $0 == "}" {exit}' "$verify"; }
WRAPPERS="$(extract_fn run_piper_speak_probe; extract_fn run_wakeword_fixture_probe)"; export WRAPPERS

run() {  # env: VERIFY_UNITS, PLAY_RC, TRANSPORT, HANG_PWDUMP, HANG_EXEC, INVASIVE
  G="$root/c$RANDOM$RANDOM"; mkdir -p "$G"; : > "$G/calls"
  RADIOBOX_VERIFY_INVASIVE="${INVASIVE-1}" G="$G" PIPEWIRE_DIAG_DIR="${DIAG_OVERRIDE:-$G/diag}" VERIFY_UNITS="${VERIFY_UNITS-radiobox-piper radiobox-pipewire}" bash -c "
    source '$repo/deploy/lib/remote.sh'
    source '$lib'
    run_remote_root() { echo \"root: \${1:0:40}\" >> \"\$G/calls\"; case \"\$1\" in *pwprobe*) case \"\${TRANSPORT:-ok}\" in 255) return 255;; empty) return 0;; 255marker) bash -c \"\$1\"; return 255;; esac;; esac; bash -c \"\$1\"; }
    failures=0
    probe_pass() { echo \"PASS \$1\"; echo \"pass: \$1\" >> \"\$G/calls\"; }
    probe_fail() { echo \"FAIL \$1\"; echo \"fail: \$1\" >> \"\$G/calls\"; failures=\$((failures+1)); }
    piper_speak_smoke() { echo 'Z7 ran' >> \"\$G/calls\"; PIPER_SPEAK_LATENCY=1ms; }
    wakeword_fixture_roundtrip_probe() { echo 'ZW6 ran' >> \"\$G/calls\"; }
    read_remote_env_value() { :; }  # Z7 null-audio check: not a null guest
    PIPER_LOG_HINT=x; WAKEWORD_LOG_HINT=x; WAKEWORD_ENV_IN_FIXTURE=0
    eval \"\$WRAPPERS\"
    pipewire_stall_preprobe
    run_piper_speak_probe
    run_wakeword_fixture_probe
    echo \"failures=\$failures\"
  " > "$G/out" 2>&1
  RC=$?; OUT="$(cat "$G/out")"; CALLS="$(cat "$G/calls")"
  DIAG="$(ls "$G"/diag/pipewire-stall-*.txt 2>/dev/null | head -1)"
}
line_of() { grep -n -m1 -- "$1" <<<"$CALLS" | cut -d: -f1; }
wav_ok() {  # RIFF/WAVE, PCM fmt chunk, size fields consistent with the file
  local w="$G/played.wav" n
  [ -r "$w" ] || return 1
  n=$(wc -c < "$w" | tr -d ' ')
  [ "$(head -c 4 "$w")" = RIFF ] && [ "$(dd if="$w" bs=1 skip=8 count=8 2>/dev/null)" = "WAVEfmt " ] \
    && [ "$(dd if="$w" bs=1 skip=36 count=4 2>/dev/null)" = data ] \
    && [ "$(od -An -tu4 -j4 -N4 "$w" | tr -d ' ')" = $((n - 8)) ] \
    && [ "$(od -An -tu4 -j40 -N4 "$w" | tr -d ' ')" = $((n - 44)) ] \
    && [ "$(od -An -tu2 -j20 -N2 "$w" | tr -d ' ')" = 1 ] \
    && [ "$(od -An -tu4 -j24 -N4 "$w" | tr -d ' ')" = 48000 ] \
    && [ "$n" -gt 1000 ] && [ -z "$(tail -c +45 "$w" | tr -d '\000')" ]
}

# Healthy: dash runs the real payload, pw-play gets a well-formed silent WAV.
run
check "healthy: exit 0, no failure" '[ "$RC" = 0 ] && grep -q "failures=0" <<<"$OUT"'
check "healthy: PW0 passes" 'grep -qF "PASS Probe PW0: silent pw-play through the PipeWire engine completed" <<<"$OUT"'
check "healthy: pw-play bounded by timeout 5 with a kill fallback" 'grep -q "^pwplay-timeout -k 2 5 pw-play /tmp/radiobox-pwprobe\." <<<"$CALLS"'
check "healthy: host-side podman exec bounded with a kill fallback" 'grep -q "^timeout -k 2 15 podman exec radiobox-piper sh -c " <<<"$CALLS"'
check "healthy: pw-play got a readable, well-formed WAV" 'wav_ok'
check "healthy: no capture, no restart" '[ -z "$DIAG" ] && ! grep -q "pw-dump\|RESTART" <<<"$CALLS"'
check "healthy: real Z7 and ZW6 wrappers run as before" 'grep -q "^Z7 ran" <<<"$CALLS" && grep -q "^ZW6 ran" <<<"$CALLS" && grep -qF "PASS Probe Z7: Piper /speak smoke completed" <<<"$OUT" && grep -qF "PASS Probe ZW6: fixture-mode wakeword round-trip" <<<"$OUT"'
check "healthy: wrappers resolve every helper" '! grep -q "command not found" <<<"$OUT"'

# Stall: capture first, then the one named failure, then Z7/ZW6 skipped.
PLAY_RC=124 run
check "stall: exactly one failure" 'grep -q "failures=1" <<<"$OUT"'
check "stall: named failure with diag path" '[ -n "$DIAG" ] && grep -qF "FAIL ✗ PipeWire engine stall (environment, not code) — diagnostics: $DIAG" <<<"$OUT"'
check "stall: diag has every section" '[ -n "$DIAG" ] && ( for s in "pw-cli ls Node" "id 42" "== pw-dump" "{\"id\":0}" journalctl "journal line" "podman logs" "pipewire log line" "podman ps" "Up 3 days"; do grep -qF "$s" "$DIAG" || exit 1; done )'
check "stall: real Z7 and ZW6 wrappers skip — engine stall, smoke/round-trip never run" 'grep -qF "PASS Probe Z7: skipped — engine stall" <<<"$OUT" && grep -qF "PASS Probe ZW6: skipped — engine stall" <<<"$OUT" && ! grep -q " ran$" <<<"$CALLS"'
check "stall: order capture < failure < Z7 skip < ZW6 skip" '
  c=$(line_of "pw-cli ls Node"); f=$(line_of "^fail: ✗ PipeWire engine stall"); z=$(line_of "pass: Probe Z7"); w=$(line_of "pass: Probe ZW6")
  [ -n "$c" ] && [ -n "$f" ] && [ -n "$z" ] && [ -n "$w" ] && [ "$c" -lt "$f" ] && [ "$f" -lt "$z" ] && [ "$z" -lt "$w" ]'
check "stall: nothing restarted" '! grep -q RESTART <<<"$CALLS"'
check "stall: every capture command bounded" '[ "$(grep -v "radiobox-piper" <<<"$CALLS" | grep -c "^timeout ")" = 5 ]'

# pw-play ignored SIGTERM, so timeout -k killed it (137): still a stall.
PLAY_RC=137 run
check "killed pw-play (137): named stall, captured" '[ -n "$DIAG" ] && grep -qF "FAIL ✗ PipeWire engine stall (environment, not code) — diagnostics: $DIAG" <<<"$OUT" && grep -q "failures=1" <<<"$OUT"'

# Host-side podman exec hangs: the 15 s bound expires and reads as a stall.
HANG_EXEC=1 run
check "hung podman exec: bounded, never unbounded" 'grep -q "^timeout -k 2 15 podman exec radiobox-piper" <<<"$CALLS" && ! grep -q UNBOUNDED <<<"$CALLS"'
check "hung podman exec: named stall, captured, Z7/ZW6 skipped" '[ -n "$DIAG" ] && grep -qF "FAIL ✗ PipeWire engine stall" <<<"$OUT" && grep -q "failures=1" <<<"$OUT" && ! grep -q " ran$" <<<"$CALLS"'

# Bare (non-invasive) verify: PW0 still runs and names the stall; Z7/ZW6 keep
# their spec'd invasive-skip passes.
INVASIVE=0 PLAY_RC=124 run
check "bare run: PW0 names the stall, Z7/ZW6 invasive-skipped" 'grep -qF "FAIL ✗ PipeWire engine stall" <<<"$OUT" && grep -q "failures=1" <<<"$OUT" && grep -qF "PASS Probe Z7: skipped — invasive probes disabled" <<<"$OUT" && grep -qF "PASS Probe ZW6: skipped — invasive probes disabled" <<<"$OUT" && ! grep -q " ran$" <<<"$CALLS"'

# Hung pw-dump: the 15 s bound expires; capture still completes.
PLAY_RC=124 HANG_PWDUMP=1 run
check "hung pw-dump: bounded by timeout 15" 'grep -q "^timeout 15 podman exec radiobox-pipewire pw-dump" <<<"$CALLS" && ! grep -q UNBOUNDED <<<"$CALLS"'
check "hung pw-dump: expiry recorded, later sections still captured" '[ -n "$DIAG" ] && grep -q "^rc=124" "$DIAG" && grep -qF "Up 3 days" "$DIAG"'

# Capture itself fails (diag dir not creatable): still one named stall red.
PLAY_RC=124 DIAG_OVERRIDE=/dev/null/diag run
check "capture fail: one named stall red, says capture failed" 'grep -qF "FAIL ✗ PipeWire engine stall (environment, not code) — diagnostics: capture failed" <<<"$OUT" && grep -q "failures=1" <<<"$OUT"'

# Other pw-play failure: named, not a stall, Z7/ZW6 still run.
PLAY_RC=1 run
check "rc=1: named non-stall failure" 'grep -qF "FAIL Probe PW0: silent pw-play probe failed (rc=1)" <<<"$OUT" && ! grep -q "engine stall" <<<"$OUT" && [ -z "$DIAG" ]'
check "rc=1: real Z7 and ZW6 run" 'grep -q "^Z7 ran" <<<"$CALLS" && grep -q "^ZW6 ran" <<<"$CALLS"'

# Transport failure: no result is neither healthy nor a stall.
# 255marker: the runner printed a marker line, then failed — still no result.
for t in 255 empty 255marker; do
  TRANSPORT=$t run
  check "transport $t: distinct named failure" 'grep -qF "FAIL Probe PW0: silent pw-play probe got no result (transport failure)" <<<"$OUT" && grep -q "failures=1" <<<"$OUT"'
  check "transport $t: no stall, no capture, Z7/ZW6 run" '! grep -q "engine stall" <<<"$OUT" && [ -z "$DIAG" ] && grep -q "^Z7 ran" <<<"$CALLS" && grep -q "^ZW6 ran" <<<"$CALLS"'
done

# No radiobox-pipewire in the manifest (real verify_manifest_has_unit): skip, no probe.
VERIFY_UNITS="radiobox-piper radiobox-resolver" PLAY_RC=124 run
check "no engine unit: skip pass, no remote call" 'grep -qF "PASS Probe PW0: skipped — radiobox-pipewire is not in this host" <<<"$OUT" && ! grep -q "^root:" <<<"$CALLS" && grep -q "failures=0" <<<"$OUT"'

# verify.sh wiring: sourced, probed before Z7/ZW6, both probes honour the skip.
check "verify.sh sources the lib" 'grep -q "^source \"\$REPO_ROOT/deploy/lib/pipewire_stall.sh\"" "$verify"'
check "verify.sh probes before Z7 and ZW6 run" '
  p=$(grep -n "^pipewire_stall_preprobe$" "$verify" | cut -d: -f1); z=$(grep -n "^run_piper_speak_probe$" "$verify" | cut -d: -f1); w=$(grep -n "^run_wakeword_fixture_probe$" "$verify" | cut -d: -f1)
  [ -n "$p" ] && [ -n "$z" ] && [ -n "$w" ] && [ "$p" -lt "$z" ] && [ "$p" -lt "$w" ]'
check "verify.sh wrappers were extracted" '[ "$(grep -c "() {$" <<<"$WRAPPERS")" = 2 ]'

printf '\n%d passed, %d failed\n' "$pass" "$fail"
[ "$fail" = 0 ]
