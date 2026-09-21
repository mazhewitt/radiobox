# Voice: Command/ResolvedPlayable are parallel 20-variant enums; adding a skill = ~8 coordinated edits in 3 crates

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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

### `SkillManifest::claims_via_regex` (moved here from issue 02, 2026-08-31)

Issue 02 proposed this as a free deletion. It isn't one — it belongs to the
registration surface described above, so it is recorded here instead.

Verified: no production code branches on the field. The only reads are two test
assertions (`radiobox-voice/src/skill.rs:533`,
`skills/reclaim_speaker.rs:243`). But it is *written* at ~25 sites across ~20
files — every skill manifest sets it — so deleting it is a 20-file mechanical
edit whose payoff is one field, and it does self-document which router phase a
skill claims in (`spotify/mod.rs:7` and `control_lights/mod.rs:5` both explain
their choice in prose).

The interesting question is not "delete it?" but "why is a field that describes
router behaviour inert?" Either the router should consult it (making the
first-phase/regex claim data-driven rather than implicit in each skill's
`claim`), or it should go — and that decision falls out of the per-skill-module
consolidation proposed below, not before it.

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

## Comments

- 2026-09-21 (scratch-loop): a ninth coordination point was added knowingly —
  `http/tools.rs::HANDLED_TOOLS` (the MCP advertised set, `mcp-advertise-only-
  handled-tools`) must stay in lockstep with the `post_tool` match arms; the
  parity test in `tests/http_tool_schemas.rs` is the tripwire. Fold it into
  whatever per-skill registration seam this issue lands.

