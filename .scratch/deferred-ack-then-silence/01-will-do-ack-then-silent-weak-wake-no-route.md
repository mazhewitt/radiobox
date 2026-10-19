# "Will do" ack, then silence: a weak-wake no-route drops the command after the satellite has already promised it

Status: needs-triage
Priority: medium (user-facing broken promise. The user is told "will do", nothing happens, and nothing tells them so.)
Reported: 2026-10-19
Reporter: Claude (post-deploy check for wake-warmup-boop-race/02. Live turn by Maz.)

## What happened

Turn `08363f7e-0e55-4af3-b7be-53735e19dff4` on 2026-10-18 (Pi, UTC). It was a
re-wake 5 s after turn `36a6fb51`, whose command had been truncated (see
`.scratch/satellite-post-wake-endpointing/02`).

```
17:37:40.249 wake   wake detected confidence=0.794 (verifier_score 0.8316, passes the 0.62 enforce gate)
17:37:42.006 wake   wake.dispatch → /listen   (capture 1725 ms, vad_speech_ms 1024)
17:37:42.923 orch   raw_transcript="i always put bread on the shopping list."   stripped=false
17:37:42.925 orch   picker: classifier confident shopping-list 0.994
17:37:43.505 wake   ack.fired_deferred path=will_do.wav          <- RADIOBOX_ACK_GRACE_MS=1500 after dispatch
17:37:43.775 orch   voice.intent ok:false (scoped shopping-list, gemma4:e4b-nvfp4, 849 ms) = no tool picked
17:37:43.775 orch   orch.recv outcome=no_speech no_route_response=silent
```

The user heard "will do". Bread was not added, and nothing was said.

## Why: two independent defects

**(a) The ack and the silence contradict each other.**
- The no-route branch stays silent when `wake_confidence < RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE`
  (default 0.80; `suppress_wakeword_no_toolcall_error`,
  `crates/radiobox-orchestrator/src/http/listen/mod.rs:873`). The wake was 0.7936.
- That gate exists so accidental wakes stay quiet. By the time the no-route
  outcome is known, though, the satellite's deferred ack fired 270 ms earlier,
  so silence is no longer discretion; it's a broken promise.
- The 0.80 gate predates the wake verifier (enforcing at 0.62 since
  2026-10-02). This wake scored 0.83 there, so the verifier had already
  judged it real.

**(b) The scoped shopping-list intent picked no tool for a plain "put bread on the shopping list".**
- ASR heard "hey jarvis" as "i always", so the wake phrase wasn't stripped.
  The sentence then reads like a statement ("I always put bread on the
  shopping list") rather than a command.
- Turn 1 (`36a6fb51`) also no-routed on the same skill, from a truncated
  "put eggs on the...". Both picked shopping-list, so routing was fine. The
  extraction failed.

## Fix candidates

For (a):
- On no-route, speak the teaching backstop (or a short "sorry, I didn't
  catch that") whenever an ack already played for this turn. The orchestrator
  could learn that from `/cancel-ack`, which it already POSTs and which could
  return `{already_fired: bool}`.
- Or retire the 0.80 wake-confidence gate for verifier-scored wakes, since
  the verifier is the better false-wake filter.

For (b): add a deterministic shopping-list pre-claim for "put/add X on/to the
shopping list" (the regex pre-claim pattern already used for BBC; see memory
`asr-model-bump-llm-decider-coupling`). That frees extraction from the leading
noise.

## Evidence

- Wake clips on the NAS: `20261018T173741Z_08363f7e-0e55-4af3-b7be-53735e19dff4_c0.7936.wav` and
  `20261018T173735Z_36a6fb51-1034-4c77-ab47-b068ba947c2a_c0.9624.wav`.
- Logs: `podman logs radiobox-orchestrator` / `radiobox-wakeword` on the Pi, 2026-10-18 17:37–17:38Z.
