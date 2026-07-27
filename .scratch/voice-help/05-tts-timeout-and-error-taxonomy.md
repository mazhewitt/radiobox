# Long help answers vs TTS timeout + misleading tts_unreachable on timeout

Status: needs-triage
Reported: 2026-07-27
Reporter: agent (found verifying voice-help on the Pi)

Two follow-ups from the 2026-07-27 voice-help verification:

1. **Piper `/speak` blocks until playback completes**, so spoken-answer
   length is bounded by `RADIOBOX_TTS_TIMEOUT_SECS`. The timers-basics help
   answer took 10.45 s against the 10 s default → the turn routed and
   composed correctly but the answer was never spoken. Mitigated by
   `tts_timeout_secs: "30"` in `group_vars/pi.yml`; consider whether the
   authored-doc shape test should also enforce a max spoken-length budget
   per answer (words ≈ seconds proxy) so authored content can't outgrow
   the timeout silently.

2. **A reqwest timeout maps to `TtsError::Unreachable` / kind
   `tts_unreachable`** (`crates/radiobox-orchestrator/src/tts.rs`) — a
   10-second-slow success reads as "service unreachable", which misled
   diagnosis (health said reachable, speak said unreachable). Split
   timeout from connect-failure in the error taxonomy.

Related: picker-classifier misroute of help questions (fixed 2026-07-27:
help rows in `sounds/picker_aug.csv` → class `llm_fallthrough`, regression
test `committed_weights_route_help_questions_to_the_aggregator`); the
routing layer needs its own CI gate — cross-file with
`.scratch/corpus-replay-per-quant-ci-gating`.
