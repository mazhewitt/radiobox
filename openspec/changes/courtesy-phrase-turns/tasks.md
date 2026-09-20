## 1. Orchestrator pre-claim

- [x] 1.1 `courtesy::is_courtesy_phrase` — normalise, strip one optional address token, exact match against the closed set (unit tests incl. "thank you, play radio 4" is NOT courtesy)
- [x] 1.2 `CourtesySkill` (regex-claim-only manifest, registered first) returning a silent terminal `SkillOutcome` (`tool: "courtesy"`, `confirmation: None`, `follow_up: None`)
- [x] 1.3 `/listen` stamps `outcome=courtesy` on `orch.recv` for that tool (integration test: Piper never called, Ollama unreachable, span stamped)

## 2. Follow-up window

- [x] 2.1 `PreCheck::Courtesy` after stop and dismissal; `WindowEffect::CloseNoTurn`; listen arm closes + completes with no spoken ack
- [x] 2.2 "no thank you" / "no thanks" stay dismissals (regression test)

## 3. Turn audit

- [x] 3.1 `classify.py`: `outcome == "courtesy"` on `orch.recv` → `non_command` before the text heuristic and the failure buckets (test fixture uses "cheers", which the text heuristic does not match)

## 4. Spec deltas (this change directory)

- [x] 4.1 ADDED requirements in speech-understanding, continued-conversation, latency-observability, turn-audit
- [ ] 4.2 Archive with `openspec archive courtesy-phrase-turns` and diff `openspec/specs/` afterwards (the archive CLI has regressed prose before — see memory `openspec-archive-cli-regresses-prose`)

## Deferred (needs a human decision)

- On the wakeword source, "thank you, jarvis." is stripped as a wake-only utterance BEFORE routing (`wake_phrase.rs:315-338`, observed prod mis-transcription of the wake phrase) and takes the late-boop/reprompt path; the pre-claim therefore covers the bare forms there. Suppressing the reprompt for courtesy-shaped wake-only utterances is a separate decision.
- No `sounds/manifest.toml` corpus row: entries are WAV-keyed; coverage is the deterministic router tests + the `/listen` integration test.
