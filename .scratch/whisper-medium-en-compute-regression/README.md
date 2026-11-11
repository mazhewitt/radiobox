# Whisper medium.en server compute doubled after the 2026-07-25 ASR redeploy

Status: needs-triage (RESCOPED 2026-11-11, Maz — tidy-up: the medium.en regression is moot, prod ASR is large-v3 on the M5 Ultra since 2026-11-01, so do not diagnose it. Remaining question only: can the shared `radiobox_asr_timeout_ms: "3000"` (`deploy/ansible/inventory/group_vars/all.yml:230`) come down now? Answer from `voice.asr` span p95/p99 on large-v3 in the span archive before any A/B) — was: ready-for-human (triaged 2026-09-13) — an A/B on the Mac Studio (`eval_asr` with the initial-prompt biasing on vs off) that needs the ASR host quiet; not loop-able from the laptop. Cheap to run, and it decides whether the 2026-07-25 timeout bump can be reverted.
Reported: 2026-08-02
Reporter: critic (surfaced reviewing the asr-deadline-miss retry; the regression
itself was observed 2026-07-26 by mazda/agent and recorded only in a comment)

## What

After the 2026-07-25 ASR redeploy, whisper `medium.en` server compute doubled
from ~300-400 ms to **620-810 ms**, putting total `voice.asr` at 900-1100 ms on
*successful* turns. Live turns at ~800 ms server compute blew the then-1500 ms
fast-path deadline while their transcripts completed correctly 0.3-0.5 s later,
surfacing to the household as "Sorry, I couldn't hear you".

The mitigation was to bump the Pi's budget 1500 → 3000 ms
(`deploy/ansible/inventory/group_vars/pi.yml:111`). The regression itself was
never diagnosed.

## Why this deserves its own issue

It is currently recorded **only** as a parenthetical inside the `pi.yml`
comment and a cross-reference from
`.scratch/archive/asr-deadline-miss-during-ollama-rewarm/`. That is misleading, because
it is the *actual* reason prod sits at 3000 ms — not the Ollama-rewarm GPU
contention that the other issue is about. Two different causes are currently
filed under one heading, and the more expensive one has no owner.

It also blocks a decision that is live right now: with the retry-once fast path
landed (2026-08-02), `pi.yml:109-110` explicitly wants the timeout revisited.
That revisit cannot be made properly while it is unknown whether 620-810 ms is
the new floor or a fixable regression.

## Leading hypothesis (from the pi.yml comment)

Initial-prompt biasing introduced in the 2026-07-25 redeploy is "the prime
suspect". Not yet tested.

## Suggested first steps

1. Confirm the regression still holds — re-measure current server compute from
   the ASR server's own logs, or the `dur_ms_server` attr on `voice.asr` spans,
   against the pre-2026-07-25 baseline.
2. If initial-prompt biasing is the suspect, A/B it directly: same WAV corpus,
   prompt on vs off, compare compute. `crates/radiobox-asr-server/` and its
   `eval_asr` binary are the surfaces.
3. Decide whether to revert the biasing, keep it and accept the compute, or
   keep it on a smaller model.

## Why it matters beyond latency

A doubled compute budget on a shared host is also what makes the box fragile to
the GPU-contention failure in
`.scratch/archive/asr-deadline-miss-during-ollama-rewarm/` — the less headroom whisper
has, the more a concurrent gemma load pushes it over. The two issues compound.

## Related

- `.scratch/archive/asr-deadline-miss-during-ollama-rewarm/` — the retry that now
  covers the tail, and the live "lower the timeout again?" question
- `deploy/ansible/inventory/group_vars/pi.yml:103-111` — the bump and its
  "revisit when the compute regression is diagnosed" note
- `.scratch/asr-client-creates-new-grpc-channel-per-call/` — the other
  contributor to per-call overhead named in the same comment
