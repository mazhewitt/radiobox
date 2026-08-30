# Voice: Command/ResolvedPlayable are parallel 20-variant enums; adding a skill = ~8 coordinated edits in 3 crates

Status: needs-triage
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (structural tax on every skill addition)

## Problem 1: the parallel enums

`crates/radiobox-voice/src/types.rs` — `Command` (line 126) and
`ResolvedPlayable` (line 312) have 20 variants each, same names, same order.
`resolve::resolve` (`resolve.rs:49-135`) does real work on exactly three:
`PlayLiveRadio` (station-name lookup), `WasteCollectionQuery` (lowercase),
`ControlLightsZoneSet` (lowercase). The other 17 arms are field-for-field
copies — `PlaySpotify` re-lists nine fields to build an identical struct.

Deletion test: delete `ResolvedPlayable` and the complexity does NOT reappear
across callers — you'd keep `Command` plus a small entity-resolution step. What
it costs today: every skill, `llm_fallthrough::dispatch_resolved`, and (until
deleted, see issue 02) `voice_bridge` all match on it, and every new tool means
editing two enums in lockstep.

## Problem 2: skill registration is scattered

Adding a skill requires coordinated edits in ~8 places across 3 crates:
`radiobox-voice/src/types.rs` (both enums), `tools.rs:1062`
(`tool_call_to_command` — a graphify god node, 61 edges), `resolve.rs`,
`radiobox-common/src/tool_schemas.rs`, `skill_prompts.rs:1311` (fragment +
tools + the hand-maintained default lists at 1105-1136), the skill's own
`*_SCOPED_SYSTEM_PROMPT`, `skills/llm_fallthrough.rs:224-276` (demux arm), and
`skills/registry.rs`. Understanding "what does the weather skill do" means
bouncing across 7 files; the aggregator fragment and scoped prompt are split
across crates by design, and a test comment (`weather/mod.rs:208-212`) exists
just to explain the split.

Related: six skills expose a second entry point
(`pub(crate) async fn dispatch_*_resolved`) beside their `Skill` trait impl so
the aggregator-fallthrough path can reach them — the trait is not the real
seam; you must know which of two doors a turn came through.

## Deepening opportunity

- Collapse to one command type + a `resolve_entities` step handling only the
  three variants that resolve anything.
- Make `dispatch_resolved` a trait method so the `llm_fallthrough` demux is a
  lookup, not a 50-line match.
- Longer term: a per-skill module owning fragment + scoped prompt + tools +
  variant + dispatch, with `skill_prompts.rs` assembling from the registry
  rather than hand-maintained lists.

Leverage: one seam (the skill trait) instead of eight edit sites; locality for
every future skill and for the mis-extraction class of bugs (cf. the
gemma nvfp4 intent misfires) which today can hide in any of the copies.
