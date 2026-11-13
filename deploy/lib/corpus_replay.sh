#!/usr/bin/env bash
# Corpus-replay leg of `make test-all` (.scratch/corpus-replay-per-quant-ci-gating
# unit 1). Replays the aggregator corpus against the prod Studio Ollama; red on
# ROUTING DRIFT or on ENVIRONMENT CHANGED (Ollama version / model digest differs
# from the fixture's meta stamp). Runs only on the prod Studio unless forced;
# every other outcome is a loud SKIP, never a silent pass.
#
#   RADIOBOX_CORPUS_REPLAY=1  force (any host, no Ollama probe)
#   RADIOBOX_CORPUS_REPLAY=0  skip
#
# Effectful seams (stubbed by scripts/tests/test_corpus_replay_gate.sh):
# corpus_replay_host, corpus_replay_ollama_up, corpus_replay_exec.

CORPUS_REPLAY_STUDIO_HOST="Mac-Studio"
CORPUS_REPLAY_OLLAMA="http://127.0.0.1:11434"

corpus_replay_host() { hostname -s; }

corpus_replay_ollama_up() {
  curl -fsS -m 3 "$CORPUS_REPLAY_OLLAMA/api/version" >/dev/null 2>&1
}

# The model is the prod default (gemma4:e4b-nvfp4); a caller's
# RADIOBOX_VOICE_MODEL must not leak in and fake an environment change.
corpus_replay_exec() {
  env -u RADIOBOX_VOICE_MODEL -u RADIOBOX_CAPTURE_CORPUS_BASELINE \
    RADIOBOX_RUN_CORPUS_REPLAY=1 OLLAMA_BASE_URL="$CORPUS_REPLAY_OLLAMA" \
    cargo test -p radiobox-voice --test corpus_replay -- --nocapture
}

run_corpus_replay() {
  local mode="${RADIOBOX_CORPUS_REPLAY:-}"
  case "$mode" in
    0)
      echo "SKIP corpus-replay (RADIOBOX_CORPUS_REPLAY=0)"
      return 0 ;;
    1)
      echo "RUN corpus-replay (forced by RADIOBOX_CORPUS_REPLAY=1)" ;;
    "")
      if [ "$(corpus_replay_host)" != "$CORPUS_REPLAY_STUDIO_HOST" ]; then
        echo "SKIP corpus-replay (not on the prod Studio)"
        return 0
      fi
      if ! corpus_replay_ollama_up; then
        echo "SKIP corpus-replay (Ollama at 127.0.0.1:11434 not answering)"
        return 0
      fi
      echo "RUN corpus-replay (prod Studio Ollama)" ;;
    *)
      echo "corpus-replay: RADIOBOX_CORPUS_REPLAY must be 0 or 1, got '$mode'" >&2
      return 2 ;;
  esac
  if ! corpus_replay_exec; then
    echo "FAIL corpus-replay: ROUTING DRIFT or ENVIRONMENT CHANGED (see message above)" >&2
    return 1
  fi
  echo "PASS corpus-replay"
}
