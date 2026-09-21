# A slow list turn outlives the 20 s listen watchdog, so its pick-from window is abandoned before the answer arrives

Status: done (2026-09-13) — both contributors fixed, `make test-all` green incl. e2e leg (c); see Decision + Residual below; needs the next Pi deploy
Reported: 2026-09-13
Reporter: claude (first `make test-all` after the 2026-09-13 archive sweep; `episode-topic-e2e.sh` leg (c) on the dev VM)

## What

"What other More or Less episodes are there?" → the orchestrator lists three
unheard episodes and opens a `pick_from` window → "the first one" is heard
correctly (`raw_transcript=the first one.`) but is routed as a **fresh**
utterance (picker → scoped LLM → `clarify:true`) instead of as the answer.
The e2e fails with `'the first one' did not play`.

The window was gone before the answer arrived. VM orchestrator journal,
2026-09-13 13:37 UTC, one turn:

| stage | dur | note |
|---|---|---|
| picker classifier sub-threshold → LLM fallback | 2.1 s | cold model: the e2e `flush_intent_model`s before every leg |
| `voice.intent` (scoped bbc) | 5.4 s | cold model again |
| listing + ranking | 1.8 s | |
| `orch.tts.confirm` (three titles) | **10.0 s, ok=false** | hit `RADIOBOX_TTS_TIMEOUT_SECS` — the list was cut off mid-sentence |
| `orch.recv` total | **19.94 s** | |
| `listen_watchdog_fired … treating listen window as abandoned` | +40 ms | `RADIOBOX_LISTEN_WATCHDOG_MS` = 20000 |
| follow-up audio "the first one" | +1.2 s | no pending window → fresh turn |

The earlier leg of the same run ("the second one", topic ask with three
candidates) succeeded at 16.7 s total with an 8.2 s TTS: same shape, 3 s
less, under the wire. So the outcome of a list turn currently depends on
whether the sum of a cold LLM and a long TTS lands under or over 20 s — and
the pick-from window is only useful *after* the TTS has finished speaking
the choices, which is exactly the part that pushes the turn over.

## Why it matters

- The household hears the list read out (possibly truncated at 10 s), says
  "the first one", and gets "which one did you mean?" or worse a fresh
  search. That is the "boop then nothing" experience for a new feature.
- It makes `make test-all` order-dependent and load-dependent: this failure
  appeared on the first run after a 20-minute local leg had just finished on
  the same laptop that serves the VM's Ollama.

## Two independent contributors

1. **The listen watchdog is armed at `/listening/start` and is neither
   cancelled nor re-armed when the `/listen` body arrives**, so it counts the
   turn's own LLM and TTS time against the user. Its documented purpose
   (`config.rs` — "if neither `/listen` nor `/listening/cancel` arrives within
   this window"; `playback-intent-state-machine` D3) is to reap a listen
   session whose `/listen` never came; a turn that arrived and is still
   speaking is not that case. In the successful "the second one" leg the same
   watchdog also fired (13:37:22.88) — harmlessly, because the follow-up was
   already being processed.
2. **The three-title list TTS exceeds the 10 s TTS budget.** The voice-help
   lesson ("TTS timeout bounds spoken length") already applies here: either
   the spoken list needs a length bound (titles only, no descriptions;
   "and two more") or list turns need a larger TTS budget.

## Decision needed

Recommended: (1) cancel the watchdog when `/listen` arrives (its job is done)
and let the follow-up window's own `window_ms` deadline — which starts at the
response — govern the answer, so a slow turn cannot self-abandon its window. Fix (2) as well by bounding
the spoken list. Alternative: raise `RADIOBOX_LISTEN_WATCHDOG_MS` in
`orchestrator.env.j2`, which is a one-line stopgap that only moves the cliff.

## Decision (2026-09-13, mazda: "agree with the watchdog fix")

**Not** cancel-on-`/listen` and **not** a longer `RADIOBOX_LISTEN_WATCHDOG_MS`.
Cancelling at `/listen` arrival would remove the backstop the after-boop
reprompt path (`http/listen/mod.rs`, "holding the listen window open for the
after-boop capture") and a satellite that never POSTs `/listening/cancel` both
rely on; lengthening only moves the cliff. Built instead: the watchdog
**defers to signs of life** (`conversation.rs`, `watchdog_verdict`). On each
wake, if the token is still current it re-sleeps when (a) a follow-up window
is live under the token — until `deadline + WATCHDOG_WINDOW_GRACE` (2 s) — or
(b) the `/listen` turn is still `Resolving` and its echo is younger than
`COALESCE_MAX_AGE` (30 s) — by at most one watchdog period. Otherwise it fires
exactly as before. Total deferral is bounded by construction; no
`JoinHandle`/`AbortHandle` (module-doc invariant 4 kept). Contributor (2)
shipped as a bound on the SPOKEN titles only (`episode_play.rs`,
`spoken_titles`: shared `<head>:` prefix dropped, question titles cut after
`?`, eight-word cap, collision fallback); candidate labels and the WhatsApp /
`/say` text statement keep full titles. Specs updated: `audio-duck-on-wake`,
`continued-conversation`, `episode-navigation`.

## Residual (2026-09-13, from the green `test-vm` run)

The bounded three-title list still ran `orch.tts.confirm dur_ms=9885 ok=true`
on the VM's Piper (~3 words/s incl. synthesis), i.e. within 2 % of the 10 s
`RADIOBOX_TTS_TIMEOUT_SECS`. The watchdog fix makes the *window* independent of
that, but the question can still be cut mid-sentence on a slow box. If it
recurs on the Pi, the next lever is a larger TTS budget for window prompts
(`dispatch_confirmation` of `prompt_spoken`), not a tighter word cap — six
words loses the distinguishing tail of real titles.

## Test surface

- Unit: `conversation.rs` watchdog tests — a turn whose processing takes
  longer than `watchdog_ms` but which opens a window at response time must
  still accept a follow-up that arrives within `window_ms` of the response.
- E2E: `deploy/satellite/tests/episode-topic-e2e.sh` leg (c), which is the
  reproduction (it passes when the laptop is idle and the model is warm).

## Evidence

VM journal excerpt saved from the run; the key lines are
`orch.tts.confirm dur_ms=10000 ok=false`, `orch.recv dur_ms=19939`,
`listen_watchdog_fired … watchdog_ms=20000` at 13:37:54.55, and the
follow-up `processing audio payload source=follow_up` at 13:37:55.72.
