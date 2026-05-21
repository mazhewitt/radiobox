# Orchestrator: split `resolve/` into bbc / playback / volume sub-namespaces

Status: needs-triage
Reported: 2026-05-21
Reporter: mazda (via improve-codebase-architecture review)

## What's there now

`src/resolve/mod.rs` re-exports 27 public functions under a flat
`resolve::` namespace, mixing three distinct concerns:

- **BBC content lookup** — `fetch_candidates`, `play_chosen`,
  `resolve_chosen` (T1/T2/T3 candidate fetch, VPID resolution).
- **Playback control** — `pause`, `stop`, `unpause`, `seek`, schedule
  lookup for live restart.
- **Volume** — `duck`, `restore`, `host_volume`.

Plus `legacy.rs` (pre-refactor wrappers `play`, `resolve`).

`ResolverError` has 11 variants spanning all three concerns; callers
in `skills/` pattern-match it but can't tell "bad input" from
"unreachable service" cleanly.

## Why this is friction

- Each caller in `skills/` could call any of the 27 functions —
  nothing in the type system says "this skill only deals with
  playback control." A new contributor reads `resolve::` and has
  to triangulate which subset is theirs.
- Several wrappers are shallow (the deletion test says they just
  move the HTTP call to the resolver). Mixed in with the deeper
  candidate-ranking + schedule-lookup logic, the shallow ones hide.
- Error handling in callers can't easily distinguish retryable
  network errors from validation errors.

## Proposed shape

Three sub-namespaces with their own error types:

- `resolve::bbc::*` — `fetch_candidates`, `play_chosen`, etc.,
  with `BbcError`.
- `resolve::playback::*` — `pause`, `stop`, `unpause`, `seek`,
  `schedule`, with `PlaybackError`.
- `resolve::volume::*` — `duck`, `restore`, `host_volume`, with
  `VolumeError`.

Collapse the trivially-shallow wrappers into their callers if the
deletion test says they earn nothing. `legacy.rs` either gets
deleted (if no callers) or absorbed into the right sub-namespace.

## Sequences with

- Enables `.scratch/orchestrator-playback-ops-above-resolve/` — that
  module wants a clean `resolve::playback::*` lower edge.

## Tests that should survive the refactor

- All existing `resolve/*` unit tests.
- Resolver integration tests under `tests/` (any that hit the HTTP
  surface of the resolver service stay intact — this is an
  orchestrator-side namespace split, not a wire change).

## Open question

Does this become a real crate split (`radiobox-resolve`) or stay a
module split inside `radiobox-orchestrator`? Probably the latter
unless something else needs to depend on it.
