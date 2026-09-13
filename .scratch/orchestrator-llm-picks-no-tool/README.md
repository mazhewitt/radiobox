# Orchestrator HTTP 500 — "model did not pick any tool — replied with prose"

Status: needs-info (re-checked 2026-09-13) — Case A stays resolved: the "did not pick any tool" path now appears only as a handled `WARN` in the maths skill (6 in 30 days, polite template spoken, no 500s). Case B (`play_spotify` HTTP 400) still needs the full 400 body from a recurrence; none seen in the last 30 days.
Reported: 2026-05-31
Reporter: mazda

## Case A resolution (2026-07-02)

A no-route turn (the model replies with prose — the empty/unintelligible-
transcript case) is now classified as a graceful USER non-event rather than an
orchestrator fault. Previously it returned **HTTP 500 `kind:internal`**, which
the satellite treats as a dispatch failure (`wakeword.py:719` warns + returns
`None`, discarding follow-up parsing) and which counts user silence as
`internal` on error dashboards.

`/listen` now returns **HTTP 200** with `{ok:false, tool:null,
result:{state:"no_speech", tts?}, error:null}` (new `refused()` envelope in
`http/mod.rs`; branch in `http/listen.rs` `post_listen` `Err` arm). The
confidence-gated apology ("Sorry, I didn't get that.") and the end-of-listen
BBC resume are unchanged; the activation is now recorded `Outcome::Refused`
(was `Error`). Regression-guarded by the updated contract tests
`http_listen::listen_no_toolcall_resumes_when_prior_listen_window_ducked`,
`listen_confident_no_route_speaks_apology`,
`listen_low_confidence_no_route_stays_silent`,
`mcp_contract_say::listen_wakeword_no_toolcall_missing_confidence_speaks_apology`,
and `level4_http_e2e` refusal fixtures.

**Case B remains open** (needs-info): pull the full HTTP 400 body for the
`play_spotify` validation failure from Pi logs and decide stricter-prompt vs.
graceful-fallback. Blocked on Pi log access.

## Cross-reference: voice-reliability-cold-start (2026-06-07)

The OpenSpec change `voice-reliability-cold-start` **partially bounds** this
issue but does not close it:

- **Bounded:** the *cold-aggregator* manifestation — when a degraded/near-miss
  utterance falls into the LLM aggregator and that aggregator is cold, the turn
  took ~14 s and returned `outcome:internal`. That change (a) keeps gemma warm
  past boot so a genuine fallthrough is ~1–2 s not ~14 s, and (b) widens the
  playback-control volume regex so common volume phrasings hit the 9 ms
  fast-path instead of the aggregator at all.
- **NOT addressed here:** the two root sub-cases in this report remain open —
  Case A (empty-transcript turn bubbling up as HTTP 500 instead of a graceful
  "didn't catch that" ack) and Case B (`play_spotify` HTTP 400 validation
  failure). Those are error-classification / schema-enforcement decisions, out
  of scope for the cold-start change. Keep this issue open for them.

## Problem

During a long wakeword-tuning session on 2026-05-31, two wake events
arrived at the orchestrator's `/listen` endpoint and came back with errors
that look LLM-side, not wake-side:

**Case A (HTTP 500, 21:33:14):**
```
dispatch to http://127.0.0.1:8080/listen returned HTTP 500:
{"ok":false,"tool":null,"result":null,
 "error":{"kind":"internal",
          "message":"model did not pick any tool — it replied with prose: \"\" (heard nothing structured)"}}
```

The user's wake confidence was 0.944, dispatched payload was 4 s of audio.
The LLM replied with empty prose (`""`) — likely the ASR transcript was
empty or near-empty and gemma4 had nothing to act on, but instead of an
empty-transcript guard the path bubbles up as a 500.

**Case B (HTTP 400, 21:36:30):**
```
HTTP 400: {"ok":false,"tool":"play_spotify",
 "result":{"tts":{"attempted":true,"audio_out":"alsa","chars":39,
                  "duration_ms":4241,"success":true,
                  "voice":"en_GB-northern_english_male-medium"}},
 "error":{"kind":"validation",...
```

LLM picked `play_spotify` and TTS spoke a response (so user heard something),
but a validation error fired downstream (truncated in the log line — need
more context).

## Why it matters

Both failures look like wake worked perfectly (high confidence detections),
but the user experiences "nothing happened" / "wrong thing happened". That's
indistinguishable from "wakeword broken" from the user's perspective and
muddies any wake-side debugging. During the high-volume-AEC investigation
these were initially conflated with wake failures and drove a lot of wrong
hypotheses.

## What we know

- Both seen on `radiobox-orchestrator.service` running model
  `gemma4:e4b-nvfp4` (per `voice.intent` span attrs)
- HTTP 500 has empty transcript implied ("heard nothing structured" +
  empty prose string)
- HTTP 400 returned tool name `play_spotify` but failed validation;
  TTS still played
- Frequency unknown — 2 events out of ~20 wake dispatches in a session

## What we don't know

- What ASR transcripts triggered each — would tell us if the problem is
  empty-transcript handling (500) or specific Spotify request shapes (400)
- Whether these are reproducible or transient
- Full HTTP 400 error body (truncated in the journalctl line)
- Whether 500 should ideally be a graceful "didn't catch that" + ack TTS
  instead of bubbling as an error

## Next steps when picked up

1. Search orchestrator logs for `model did not pick any tool` and `kind":"validation"` over the last week to gauge frequency
2. Pull the full 400 error body for the case-B turn (turn_id is in the
   nearby span; cross-reference orchestrator logs)
3. Check `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`
   (or wherever the "model did not pick any tool" string lives) and decide:
   should empty-transcript turns be classified as user error (silent ack)
   rather than orchestrator internal error (HTTP 500)?
4. For HTTP 400 on play_spotify: examine the validation error structure
   and decide whether the LLM's tool args need stricter schema enforcement
   in the prompt vs. graceful fallback on validation failure

## Why I'm flagging this now

- Discovered while investigating the wakeword-during-music issue
  (resolved separately via PP_ECHOONOFF=0 — see
  [wakeword-high-volume-aec](../wakeword-high-volume-aec/))
- Not blocking, but creates ongoing user-facing confusion
- Worth catching before it gets blamed on wake/AEC again
