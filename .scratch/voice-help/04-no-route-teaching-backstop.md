# No-route teaching backstop: off-menu requests point at help instead of sounding like ASR failure

Status: ready-for-agent (decided 2026-09-21, Maz: **go** — implement via OpenSpec promotion (`/opsx:ff` semantics from this file's design sketch); wording derived from the authored help overview, one source of truth; `suppress_wakeword_no_toolcall_error` and `no_route_wake_confidence` gating byte-identical — only the confident-wake, real-transcript no-route case changes wording)
Reported: 2026-07-22
Reporter: mazda (from the voice-help explore session)

Today an off-menu request ("hey jarvis, order a pizza") lands in the
no-route path and gets **"Sorry, I didn't get that."**
(`crates/radiobox-orchestrator/src/http/listen/mod.rs:637`) — which sounds
like the assistant misheard, so the user repeats themselves louder. With
the help skill in place, a confident-wake no-route can become a teaching
moment: "I can't do that — I can play radio and podcasts, set timers, and
a few other things. Ask me what I can do."

Context: the aggregator prompt deliberately dropped prose refusals in slice
S3 (`skill_prompts.rs:24-27`) because they failed silently — so the
*handler*, not the LLM, is the right place for capability-aware refusal
wording. This issue changes only the no-route response string selection.

## Design sketch

- In the no-route branch, replace the generic apology with a short
  capability-pointer message (reuse/derive from 02's authored top-level
  overview — one source of truth, don't fork the wording).
- **Preserve all existing gating**: `suppress_wakeword_no_toolcall_error`
  and `no_route_wake_confidence` behaviour must be unchanged — a false
  wake must stay silent, not deliver a capabilities pitch to an empty
  room. Only the *confident-wake, real-utterance* case changes wording.
- Consider two variants: utterance transcribed but unroutable → teaching
  message; ASR produced nothing usable → keep the current "didn't get
  that" (it genuinely didn't hear). Don't conflate the two failure modes.

## Gates to land

- **G4**: 02 landed; wording sourced from 02's overview content.
- Tests cover: confident wake + off-menu utterance → teaching message;
  low-confidence wake → silence (unchanged); ASR-empty → unchanged
  apology.
- Log/observability: keep the no-route reason distinguishable in logs so
  false-wake analytics (`analyse-logs` wake-confidence work) aren't
  polluted by the wording change.
- `make test-all` green.


## Comments

- 2026-09-21 (Maz, via scratch-loop): go for promotion. The loop's iteration = proposal + spec delta + tasks, then task group 1.
