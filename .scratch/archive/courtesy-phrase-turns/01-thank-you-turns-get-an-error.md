# Courtesy-phrase turns ("thank you", "thanks jarvis") fall through to an error path

Status: done (implemented 2026-09-20; spec deltas in `openspec/changes/courtesy-phrase-turns/` await archive; two human decisions deferred, see Comments) — decision 2026-09-20 (Maz): special-case courtesy phrases in the orchestrator BEFORE the LLM aggregator, as a deterministic pre-claim (the same mechanism the ASR-bump/decider coupling fix used — regex pre-claims, see memory `asr-model-bump-llm-decider-coupling`), returning a new terminal outcome `courtesy` that plays NOTHING (or a short canned acknowledgement if one exists — default: silence) and never reaches `speak_error`. Test surface: the routing unit tests around the pre-claim table + a `corpus_routing_matrix` row / `radiobox-voice` eval-corpus row for "thank you", "thanks", "thank you jarvis", "no thank you" (the last is already a follow-up-window NEGATIVE in `follow_up.rs:155` — keep that behaviour inside an open yes/no window; the new pre-claim applies only outside one). No cross-service contract change.
Reported: 2026-09-20
Reporter: Maz + Claude (hoisted from `.scratch/m5-ultra-studio-upgrade/01`, "Not fixed by hardware")

## Symptom

The turn audit classifies courtesy phrases as `non_command` ("courtesy phrase
(thank you/thanks)", `tools/turn_audit/src/classify.py:172`) — benign for the
metrics, but on the box the turn still runs the aggregator, falls through, and
ends on the error path. Loki evidence 2026-09-19 (turn `5806a4d7…`):
`voice.intent scope=aggregator ok=false` (923 ms) → `orch.tts.error` (2.5 s) →
`orch.recv outcome=no_speech route_path=aggregator_fallthrough`. The user says
"thank you" and gets a spoken error ~3.5 s later. `non_command` was 166 of 698
turns last month; the courtesy share is not separated in the report yet —
part of the agent's job is to log the pre-claim so the next audit can count it.

## Decision (recorded)

- Deterministic pre-claim, not an LLM tool: the transcript, after wake-phrase
  stripping (`wake_phrase.rs` already handles "thank you, jarvis"), matched
  case-insensitively against a small closed set: `thank you`, `thanks`,
  `thank you very much`, `cheers`, `ta`, optionally followed/preceded by
  `jarvis`. Anything longer than the phrase itself (e.g. "thank you, play
  radio 4") is NOT a courtesy turn and must route normally — test that.
- Outcome: terminal, `outcome=courtesy`, no TTS, no error, follow-up window
  NOT opened. Emit it on the `orch.recv` span so `classify.py` can key on it
  (add the outcome to its known table in the same change; it lives in
  `tools/turn_audit/src/classify.py:80` "Outcomes the orchestrator sets").
- Inside an open yes/no follow-up window, "no thank you" keeps its existing
  negative meaning (`follow_up.rs`); plain "thank you" inside a window closes
  the window silently.

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done.** `courtesy.rs`
  (`is_courtesy_phrase`: normalise → strip one optional leading/trailing
  address token → EXACT match on the closed set incl. `thanks very much`),
  `skills/courtesy.rs` (regex-claim-only skill, registered first, silent
  terminal `SkillOutcome` tool `courtesy`), `/listen` stamps
  `outcome=courtesy` on `orch.recv`, follow-up `PreCheck::Courtesy` after
  stop/dismissal → `CloseNoTurn` with NO spoken ack ("no thank you"/"no thanks"
  stay dismissals), `classify.py` keys on the span outcome before every other
  bucket. Tests: courtesy unit (5), skill (2), router (+2), follow_up (+2),
  `tests/courtesy_turn.rs` (2 real `/listen` turns through the production
  registry: Ollama pointed at a closed port, Piper stub called 0 times, span
  stamped; second one closes an open window silently), `test_classify.py` (+1,
  fixture "cheers" so only the span path can classify it). RED→GREEN on three
  separate reds; mutation (claim disabled) RED on router + integration tests.
  `cargo test -p radiobox-orchestrator` EXIT=0 (50 binaries), turn_audit pytest
  105 passed. Critic blockers = missing spec deltas → filed as OpenSpec change
  `courtesy-phrase-turns` (ADDED requirements in speech-understanding,
  continued-conversation, latency-observability, turn-audit; `openspec validate`
  ok; archive still to run, diff `openspec/specs/` afterwards). Substitutions vs
  the decision text: no `sounds/manifest.toml` corpus row (WAV-keyed) — router +
  `/listen` tests instead. **Deferred for a human:** (1) on the wakeword source
  "thank you, jarvis." is stripped as a wake-only utterance BEFORE routing
  (`wake_phrase.rs:315-338`) and takes the reprompt path, so the claim covers
  the bare forms there; suppressing that reprompt for courtesy-shaped wake-only
  utterances is a separate call. (2) turn-audit now trusts the orchestrator's
  verdict for these turns (no misroute net for them) — accepted given exact match.
