## 1. Orchestrator

- [x] 1.1 `/listen` `StrippedEmpty` arm: on `source=wakeword` + `courtesy::is_courtesy_phrase(raw_transcript)`, continue the pipeline with the raw transcript (the `CourtesySkill` pre-claim ends the turn) and log `wake.stripped_empty_courtesy` at INFO
- [x] 1.2 Integration test `courtesy_addressed_to_the_wake_name_beats_the_wake_only_reprompt` (Piper never called, Ollama unreachable, no `stripped_empty`/`expecting_reprompt`, span `outcome=courtesy`)
- [x] 1.3 Genuine wake-only regression stays green: `http_listen_follow_up::wake_phrase_only_transcript_reprompts_and_holds_the_listen_window` and `wake_phrase::wake_only_utterance_strips_however_whisper_heard_the_hey`

## 2. Spec delta (this change directory)

- [x] 2.1 MODIFIED "Wake-phrase strip before LLM invocation" — trailing-j-word scenario no longer names "thank you, jarvis."; new courtesy-precedence scenario
- [x] 2.2 Archive with `openspec archive courtesy-beats-wake-only-strip` and diff `openspec/specs/` afterwards (the archive CLI has regressed prose before)
