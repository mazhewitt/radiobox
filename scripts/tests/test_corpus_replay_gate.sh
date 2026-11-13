#!/usr/bin/env bash
# Guard for .scratch/corpus-replay-per-quant-ci-gating unit 1: the test-all
# corpus-replay leg (deploy/lib/corpus_replay.sh) runs only on the prod Studio
# with Ollama answering, =1 forces, =0 skips, everything else is a loud SKIP.
# The real lib is sourced; only the effectful seams (host, Ollama probe,
# cargo) are stubbed as bash functions defined after sourcing (no temp
# executables: macOS fresh-exec stall). Cannot prove the Rust leg goes red: that is
# `cargo test -p radiobox-voice --test corpus_replay` (verdict tests).
# The caller's RADIOBOX_CORPUS_REPLAY / RADIOBOX_VOICE_MODEL are cleared per
# case and the whole suite is re-run with each exported (regression for the
# 2026-11-12 escalation, finding 1).
# shellcheck disable=SC2016,SC2034,SC2329  # checks are eval-ed strings; stubs called indirectly
set -uo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
lib="$here/../../deploy/lib/corpus_replay.sh"
pass=0; fail=0
ok()  { printf 'PASS %s\n' "$1"; pass=$((pass+1)); }
bad() { printf 'FAIL %s\n' "$1"; fail=$((fail+1)); }
check() { if eval "$2"; then ok "$1"; else bad "$1"; fi; }

stubs='
corpus_replay_host() { echo "$STUB_HOST"; }
corpus_replay_ollama_up() { [ "$STUB_OLLAMA" = up ]; }
corpus_replay_exec() { echo "EXEC model=${RADIOBOX_VOICE_MODEL:-unset}"; return "${STUB_EXEC_RC:-0}"; }
'

run() {  # run VAR=val ... ; sets RC, OUT
  OUT="$(env -u RADIOBOX_CORPUS_REPLAY -u RADIOBOX_VOICE_MODEL "$@" \
    bash -c "source '$lib'
$stubs
run_corpus_replay" 2>&1)"
  RC=$?
}

suite() {
  local tag="$1"
  run STUB_HOST=radiobox-laptop STUB_OLLAMA=up
  check "$tag not-Studio -> loud SKIP, rc 0" '[ $RC = 0 ] && [[ $OUT == *"SKIP corpus-replay (not on the prod Studio)"* ]] && [[ $OUT != *EXEC* ]]'

  run STUB_HOST=Mac-Studio STUB_OLLAMA=up
  check "$tag Studio + Ollama up -> RUN" '[ $RC = 0 ] && [[ $OUT == *"RUN corpus-replay"* ]] && [[ $OUT == *EXEC* ]] && [[ $OUT == *"PASS corpus-replay"* ]]'

  run STUB_HOST=Mac-Studio STUB_OLLAMA=down
  check "$tag Studio + Ollama down -> loud SKIP" '[ $RC = 0 ] && [[ $OUT == *"SKIP corpus-replay (Ollama"* ]] && [[ $OUT != *EXEC* ]]'

  run STUB_HOST=Mac-Studio STUB_OLLAMA=up STUB_EXEC_RC=101
  check "$tag replay red -> leg red" '[ $RC != 0 ] && [[ $OUT == *"FAIL corpus-replay"* ]]'

  run RADIOBOX_CORPUS_REPLAY=1 STUB_HOST=radiobox-laptop STUB_OLLAMA=down
  check "$tag =1 forces off-Studio" '[ $RC = 0 ] && [[ $OUT == *"forced"* ]] && [[ $OUT == *EXEC* ]]'

  run RADIOBOX_CORPUS_REPLAY=0 STUB_HOST=Mac-Studio STUB_OLLAMA=up
  check "$tag =0 skips on Studio" '[ $RC = 0 ] && [[ $OUT == *"SKIP corpus-replay (RADIOBOX_CORPUS_REPLAY=0)"* ]] && [[ $OUT != *EXEC* ]]'

  run RADIOBOX_CORPUS_REPLAY=yes STUB_HOST=Mac-Studio STUB_OLLAMA=up
  check "$tag bad value -> red" '[ $RC = 2 ] && [[ $OUT != *EXEC* ]]'
}

if [ "${CORPUS_GATE_INNER:-0}" = 1 ]; then
  suite "[${RADIOBOX_CORPUS_REPLAY:-unset}]"
  echo "corpus-replay gate: $pass passed, $fail failed"
  [ "$fail" = 0 ]; exit
fi

suite "[clean]"
# The suite must hold whatever the caller exported (finding 1, 2026-11-12).
for v in 0 1; do
  if RADIOBOX_CORPUS_REPLAY=$v RADIOBOX_VOICE_MODEL=other:model CORPUS_GATE_INNER=1 \
       bash "${BASH_SOURCE[0]}" >/dev/null 2>&1; then
    ok "suite green with RADIOBOX_CORPUS_REPLAY=$v exported"
  else
    bad "suite green with RADIOBOX_CORPUS_REPLAY=$v exported"
  fi
done

echo "corpus-replay gate: $pass passed, $fail failed"
[ "$fail" = 0 ]
