# Deferred speech ack collides with Piper-TTS answers on fast skills

Status: ready-for-agent

## Symptom

On UTM, asking "Hey Jarvis, when is the next Mr Green day?" produces:

1. Speech-end tick (~80 ms click) — correct, this is the "I heard you" cue.
2. Deferred speech ack ("right you are" / "aye alright" / "will do") at ~1500 ms — **collides** with…
3. The Piper-spoken answer ("Mr. Green collection is next Saturday, the 30th of May.").

The user hears the ack and the answer overlapping. Same will happen on any other Piper-only fast skill (weather, maths, the shopping-list query reply, etc.) — the bug is not Mr.-Green-specific; it just surfaced during the `extend-waste-collection-mr-green` rollout on 2026-05-23.

### Reproduction

1. `make deploy-utm` with a build that includes `extend-waste-collection-mr-green` (or any other Piper-only skill).
2. Speak "Hey Jarvis, when is the next Mr Green day?" into the UTM mic.
3. Expected (after fix): only the prose plays.
   Actual: deferred speech ack plays on top of the prose at roughly the 1.5 s mark.

Tighter loop without voice: hit `/say` directly and listen — same collision because the deferred ack is anchored on the wake-loop's speech-end moment, not on the `/say` HTTP path.

```
curl -sS -X POST http://192.168.64.5:8080/say \
  -H 'Content-Type: application/json' \
  --data '{"text":"when is the next Mr Green day"}'
```

Any of these phrasings reproduce: "when is the next Mr Green day?", "when is the next Mr Green pickup?", "is it Mr Green day on Saturday?", "how many Mr Green days this month?", "what's the next collection?".

## Root cause

`defer-speech-ack-with-tick` (commit `880c487`, 2026-05-23) schedules the deferred ack at `RADIOBOX_ACK_GRACE_MS` (default 1500 ms) and relies on `/play-canned/<id>` to cancel it via `cancel_pending_ack("play_canned")` (see [`satellite/src/wakeword.py:1715`](../../satellite/src/wakeword.py#L1715)).

But Piper-TTS answers don't go through `/play-canned/`. The orchestrator's `dispatch_confirmation` ([`crates/radiobox-orchestrator/src/confirmation.rs:93`](../../crates/radiobox-orchestrator/src/confirmation.rs#L93)) falls back to `speak_for_voice` which hits the Piper service directly. Piper renders + plays the WAV without ever touching the satellite, so `cancel_pending_ack` never fires and the deferred ack lands on top of the prose.

The original design assumption — "fast paths use canned, slow paths use Piper" — is wrong for the growing set of fast skills whose answer is dynamic prose (waste-collection, weather summaries, count-month, "what's playing", etc.).

## Proposed fix

Add a `POST /cancel-ack` endpoint on the satellite that wraps `cancel_pending_ack("orchestrator_speech")`. Add `SatelliteClient::cancel_ack()` in the orchestrator. Call it from `dispatch_confirmation` on the **Piper fallback path** before `speak_for_voice` runs — i.e. as soon as we know the response will be Piper-rendered prose. The satellite's `cancel_pending_ack` is already idempotent and no-op when no ack is armed, so spurious calls are safe.

Why call it on the orchestrator side rather than have Piper do it:
- Piper is a generic TTS service shared with future synthesisers (Coqui, etc.); embedding satellite knowledge there is a layering violation.
- The orchestrator already owns the satellite client and the "what kind of reply is this" decision.

Alternative considered: make `/speak` on Piper notify the satellite. Rejected for the layering reason above.

## Out of scope / non-goals

- Keeping the ack for slow LLM-driven Piper turns (BBC search, the LLM aggregator path). The grace window is 1500 ms — Piper renders sub-300 ms, so even on slow orchestrator paths the cancel call would land well before the ack fires. If experience shows we DO need the ack for slow Piper turns, gate the cancel on a "fast-skill" flag — but defer that until the data says so.
- Refactoring the wake-loop dispatch paths (covered by [`wake-loop-four-dispatch-paths-refactor`](../wake-loop-four-dispatch-paths-refactor/README.md)).
- Tuning `RADIOBOX_ACK_GRACE_MS` (the cue itself is fine; the collision is the bug).

## Suggested OpenSpec change name

`cancel-deferred-ack-on-piper-fallback`

## Test plan

1. UTM smoke: ask "when is the next Mr Green day?" and confirm only the prose plays (no overlapping "right you are").
2. UTM smoke: ask "what's the weather like today?" and confirm same.
3. UTM smoke: ask "play radio 4" — the orchestrator dispatches a canned ack and then starts playback. Confirm the canned ack still plays (cancel-ack on Piper must not break the canned path).
4. UTM smoke: ask a slow LLM-aggregator question (e.g. "play the in our time about beethoven"). Confirm the ack still fires during the search delay if the satellite hasn't yet seen `/play-canned` or `/cancel-ack`. If the orchestrator's aggregator path also produces Piper-rendered prose, decide whether to suppress the ack there too.
5. Unit test the satellite endpoint: `POST /cancel-ack` returns 202 and `cancel_pending_ack` is invoked.
6. Unit test `SatelliteClient::cancel_ack` returns Ok on 202 and tolerates transport errors silently.

## Discovered

2026-05-23, during UTM voice testing of `extend-waste-collection-mr-green`.
