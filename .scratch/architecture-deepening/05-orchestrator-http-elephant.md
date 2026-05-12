# Deepen: orchestrator http.rs is 3679 lines and pulls everything inward

Status: wontfix (partially addressed by skills-router slice)

Closed by openspec change skills-router (2026-05-12). Intent dispatch
and tool dispatch are now per-skill modules under
`crates/radiobox-orchestrator/src/skills/`; `post_listen` and
`post_say` route through `SkillRouter`. The confirmation voice
choreography moved into a single `dispatch_confirmation` seam
(addressing issue 01 partially — see that issue's note).

http.rs LOC: 3306 (down from 3679). Below the design's ≤1200 target,
there's more to do: each skill still delegates to the legacy
`execute_voice_resolved_command` via `shared::dispatch_via_legacy`,
and `intent_regex.rs` is still referenced from each skill's
`try_match`. Folding those bodies into the skills themselves (and
deleting `intent_regex.rs`) is a worthwhile follow-up but no longer
gated on this issue's framing — the deeper structure is in place.

Original status: needs-triage
Reported: 2026-05-11
Reporter: mazda
Source: /improve-codebase-architecture review

## Files

- [crates/radiobox-orchestrator/src/http.rs](../../crates/radiobox-orchestrator/src/http.rs) (3679)
- Sibling concerns already factored: [activations.rs](../../crates/radiobox-orchestrator/src/activations.rs), [chime.rs](../../crates/radiobox-orchestrator/src/chime.rs), [on_demand.rs](../../crates/radiobox-orchestrator/src/on_demand.rs), [ranking.rs](../../crates/radiobox-orchestrator/src/ranking.rs), [resolve.rs](../../crates/radiobox-orchestrator/src/resolve.rs), [voice_bridge.rs](../../crates/radiobox-orchestrator/src/voice_bridge.rs), [whatsapp.rs](../../crates/radiobox-orchestrator/src/whatsapp.rs)

## Problem

Inverted from the others — not shallow modules, but one module so large that every orchestrator concern (intent dispatch, resolver calls, confirmation voice, WhatsApp, timers, activations) routes through it. Without breaking it open, issue 01 (confirmation voice) can't be solved at its proper seam.

## Deletion test

Inverted: this module would benefit from *pushing complexity outward* into named deep modules (e.g. `IntentDispatch`, `Confirmation`, `OnDemandSession`) rather than pulling it in. Each extracted seam would carry its own interface and own its own test surface.

## Deepening sketch

Survey the file first to identify natural sub-modules — likely candidates: intent → tool dispatch; confirmation voice (issue 01); resolver-call lifecycle (start/stop/now-playing); WhatsApp send path; activations endpoints. Extract one at a time, behaviour-preserving.

## Notes

- Highest-leverage but largest-blast-radius candidate. Recommend doing 01 + 03 first to build muscle, then this.
- A good first sub-step: produce an inventory of route handlers vs business logic inside `http.rs` and use that to pick the first extraction.
