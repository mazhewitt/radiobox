## Why

A turn whose whole utterance is a courtesy phrase ("thank you", "thanks",
"cheers") is not a command, but it ran the LLM aggregator, picked no tool and
ended on the spoken no-route apology ~3.5 s later (prod turn `5806a4d7…`,
2026-09-19: `voice.intent scope=aggregator ok=false` → `orch.tts.error` →
`orch.recv outcome=no_speech route_path=aggregator_fallthrough`). The turn
audit already labels such turns `non_command` from the transcript, so the
metrics hid a poor experience. Origin: `.scratch/courtesy-phrase-turns/01`,
hoisted from `.scratch/m5-ultra-studio-upgrade/01` ("Not fixed by hardware").

## What Changes

- **Add** a deterministic courtesy pre-claim in the orchestrator (regex-claim
  skill `courtesy`, registered first): an utterance that, after normalisation
  and an optional leading/trailing wake-name token, EXACTLY matches a small
  closed set (`thank you`, `thanks`, `thank you very much`, `thanks very much`,
  `cheers`, `ta`) is a terminal non-command: nothing is spoken, no error, no
  follow-up window, no LLM call. Anything longer routes normally.
- **Add** `outcome=courtesy` on the `orch.recv` span of such a turn — the first
  `outcome` value stamped on an `ok=true` span; it is reserved vocabulary for
  terminal non-command classifications, distinct from the failure kinds.
- **Add** a courtesy class to the follow-up reply resolution: a bare courtesy
  phrase inside an open window closes the window silently (no spoken ack, no
  new turn). Negated forms ("no thank you", "no thanks") remain dismissals.
- **Add** the span-based trigger to the turn audit's `non_command` bucket.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `speech-understanding` — courtesy phrases are terminal non-command turns.
- `continued-conversation` — a bare courtesy reply closes the window silently.
- `latency-observability` — `orch.recv.attrs.outcome` on a successful turn.
- `turn-audit` — span-stamped courtesy turns are `non_command`.

## Impact

Orchestrator (`courtesy.rs`, `skills/courtesy.rs`, `follow_up.rs`,
`http/listen/{mod,follow_up}.rs`, registration in `server.rs`) and
`tools/turn_audit/src/classify.py`. No cross-service HTTP contract change; the
satellite receives an ordinary OK `/listen` response with no speech.
