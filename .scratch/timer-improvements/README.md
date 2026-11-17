# Timer improvements — issue series

Source: code review of the timer stack (2026-07-07) ahead of two planned
changes: **better TTS** and **multi-timer support**. The review found one real
bug (canned timer acks are never played), one structural refactor both planned
changes converge on (two parallel ack mechanisms → one confirmation seam), and
the set of seams multi-timer will have to open.

## Priority order

| # | Issue | Why this position |
|---|-------|-------------------|
| 01 | [Canned timer acks are never played](../archive/timer-improvements/01-canned-ack-dead-path.md) | **FIXED + archived** (09ade97, live-VM verified 2026-07-08) — the seam unification the later work builds on has landed |
| 02 | [Better-TTS readiness: single TTS seam + canned re-bake story](02-better-tts-readiness.md) | Prep/design for the TTS change; depends on 01 landing so there is only one seam to change |
| 03 | [Multi-timer core: TimerService collection + labels + versioned persistence](03-multi-timer-core-service.md) | Pure-Rust foundation for multi-timer; independent of intent-surface decisions |
| 04 | [Multi-timer fire pipeline: announce which timer, handle overlapping fires](04-multi-timer-fire-pipeline.md) | Needs 02 (speaks labels via TTS) and 03 (timer identity/labels exist) |
| 05 | [Multi-timer intent surface: schemas, prompts, regexes, disambiguation](05-multi-timer-intent-surface.md) | Riskiest layer (nvfp4 extraction fragility) — land last, corpus-gated |
| 06 | [Small timer cleanups](../archive/timer-improvements/06-small-timer-cleanups.md) | **DONE + archived** 2026-09-24 (item 1, item 3 start-silences-chime, and the `i-didnt-catch-that` note fix). Items 2/4/5 live in 01/03/05 |

## 2026-11-11 re-sequencing (Maz)

02 (better TTS) is now a Studio bake-off spike. 04 and 05 no longer wait for it: they use whatever engine sits behind the confirmation seam (Piper today), so an engine swap later is invisible to them. 03 is done. Order: 04 (decisions, then OpenSpec) → 05. The 02 bake-off runs in parallel.

**2026-11-17 (Maz):** 02 is deferred — the bake-off is skipped for now. 04 and 05 are unaffected.

## Sequencing rationale

Multi-timer acks can't be enumerated as canned WAVs ("your pasta timer is
done"), so announcements shift TTS-first — which is why better TTS comes
before multi-timer, and why both need the ack/confirmation unification (01)
first. 03 and 04/05 split multi-timer so the mechanical service core isn't
blocked on the LLM-surface design decisions.

Promotion path per `docs/agents/issue-tracker.md`: 01 and 06 are small enough
to fix directly from here; 02–05 should each become an OpenSpec change (02
and 03 could promote immediately; 04/05 after 02/03 land).
