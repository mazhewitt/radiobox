# Orchestrator: post_listen is a ~610-line turn with no pure decision core (satellite already solved this)

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (testability of the most behaviour-critical path)

## Problem

`crates/radiobox-orchestrator/src/http/listen/mod.rs:185-793` — the turn
lifecycle (span setup, empty-transcript short-circuit, follow-up resolution,
routing, Ok/Err shaping, TTS diagnostics, activation recording,
conversation-epoch bookkeeping) is one uninterrupted async body. The submodules
(`ingest.rs`, `asr.rs`, `follow_up.rs`, `activation.rs`) carved out the easy
seams, but the decision tree itself has no pure core: inline coverage for the
module is 157 lines, everything else is exercised only through full-server
integration tests (`tests/http_listen*.rs`, ~1900 lines).

CONTEXT.md holds up the satellite's `turn_policy.py` as the model: "two pure
functions over plain facts… testable as an input→action table with no audio
device, no orchestrator, no fixtures". The orchestrator's equivalent turn has
no such policy object — and the bug-storm assessment already concluded the
failures that hurt were ones the integration suite doesn't catch.

Related, same shape at smaller scale: `on_demand.rs::execute` (248-457) — the
pure parts (`classify_llm_outcome`, `verdict_for_outcome`, `offered_shortlist`)
ARE extracted and well-tested, but the remaining orchestration (resolver race,
spawned TTS interstitial with hand-carried epoch/warmup, load-bearing
`tracing::info!` contract, four trailing side effects) is unreachable from a
unit test.

## Deepening opportunity

Extract a pure `TurnDecision` (facts in → action out) mirroring
`turn_policy.py`, with `post_listen` as the driver that gathers facts and
enacts results. The decision table becomes unit-testable; the integration suite
stops being the only witness to routing/suppression rules. This is the highest-
leverage testability item in the survey and directly addresses the corpus-replay
/ health-probe blind spots called out in the bug-storm assessment.
