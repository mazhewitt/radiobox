# Voice: Command/ResolvedPlayable are parallel 20-variant enums; adding a skill = ~8 coordinated edits in 3 crates

Status: done (2026-09-30 — all outstanding gates passed: `make test-all` EXIT=0 on 2026-09-30 (deploy-vm + VM e2e green with this code in) and Maz's Pi `update-pi` from the clean default workspace at cbf6b162 (Pi up and working, `make verify-pi` EXIT=0)) — was: ready-for-agent (code landed 2026-09-28 — 04-A and 04-B both done; `make deploy-vm` + `make test-all`, then Maz's `update-pi` from a clean workspace, outstanding) — was: ready-for-agent (04-A code landed 2026-09-28, 04-B outstanding — delete `Command`; then deploy-vm + test-all, and Maz's update-pi from a clean workspace) — was: ready-for-agent (decided 2026-09-28, Maz — narrow first slice: units 04-A parity test, then 04-B delete `Command`; per-skill module seam, `dispatch_resolved`-as-trait-method and `claims_via_regex` stay parked on-touch, trigger = next new skill. Run BEFORE 06, strictly serial) — was: ready-for-human (parked 2026-09-28 — re-verified 2026-09-27: still valid and grown (21+21 variants, 11–13 edit sites, 15 fan-out entry points, two prompt/tool assembly paths with no parity test); not yet given a go/no-go. Sequencing note: 03, 05, 08, 09 and the free parts of 11 are done, so this is the largest un-decided orchestrator item; the natural trigger is the next new skill, when the per-skill-module seam pays for itself immediately) — was: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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

- 2026-09-28 (scratch-loop, opus-implementer + adversarial-critic) — **04-A landed.**
  New test `skills::assembly_snapshot_tests::default_intent_surface_matches_registry_aggregate`
  (crates/radiobox-orchestrator/src/skills/assembly_snapshot_tests.rs) builds the lights-on
  test registry and asserts: (1) `default_intent_tools()` names/order == `LlmAggregate::from_registry(..).tools()`;
  (2) `default_intent_prompt()` byte-equal to the aggregator system prompt; (3) the test
  builder registers the same skills in the same order as server.rs's `.skill(Box::new(X::new`
  list (both read via `include_str!`, scan scoped to `build_test_registry_with_lights`).
  Allow-list documented on the test: control_lights schema bytes (live zone roster) → names
  compared, not schemas; lights-off prod has no control_lights → parity vs lights-on
  registry; `CourtesySkill` excluded, asserted to contribute no fragment/tools.
  **No drift found** — no production prompt/tool content changed. Deleted the hard-coded
  `default_intent_tools_count` (`len()==21`) test in crates/radiobox-voice/src/tools.rs
  (subsumed). Fixed stale header in skills/scoped_extract.rs (every scoped skill incl.
  `control_lights/scoped.rs` uses the helper). Mutations (3, all red): drop
  `maths_tools()` from `default_intent_tools()`; drop the `MathsSkill` line from the test
  builder; (the earlier self-scan false red fixed by scoping). Gate: `cargo check
  --workspace --tests` ok, `make test-local` EXIT=0. Deferred: openspec/specs/skill-routing/spec.md
  aggregator order still omits control-lights and help (needs a change delta); module doc of
  assembly_snapshot_tests.rs still lists only two structural guards. 04-B next.

- 2026-09-21 (scratch-loop): a ninth coordination point was added knowingly —
  `http/tools.rs::HANDLED_TOOLS` (the MCP advertised set, `mcp-advertise-only-
  handled-tools`) must stay in lockstep with the `post_tool` match arms; the
  parity test in `tests/http_tool_schemas.rs` is the tripwire. Fold it into
  whatever per-skill registration seam this issue lands.


- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid; the counts moved and the edit-site list was partly wrong.**
  - Enums: `Command` and `ResolvedPlayable` are now **21** variants each (`ListEpisodes` added 2026-09-12), still 1:1 and same order, but three names differ (`PlayLiveRadio`↔`LiveStation`, `PlayAudio`↔`Audio`, `PlaybackControl`↔`Playback`). `resolve.rs:49-152`: still exactly 3 arms do work; 18 are field copies. Nothing has collapsed since Aug 30 — the duplication grew by one variant.
  - Edit sites: the real count is **11–13 across ~10 files** for an aggregator-routed tool, not 8. Wrong in the note: `registry.rs` is a generic builder (registration is `.skill(Box::new(..))` in `server.rs:643-675` + `pub mod` in `skills/mod.rs`); `radiobox-common/src/tool_schemas.rs` is only for MCP POST handlers and no voice-skill commit touched it; `HANDLED_TOOLS` is opt-in for MCP-exposed tools only (since 5dd58ea3, 09-21, `GET /mcp/tools` filters by it, so a non-MCP tool no longer breaks `tests/http_tool_schemas.rs`). Missing from the note: `radiobox-voice/src/lib.rs:60-82` (`intent_kind`), `radiobox-voice/src/eval.rs:363` (`describe`), `skills/shared.rs:82` (`activation_args_for`, exhaustive), `skills/assembly_snapshot_tests.rs` (hard-coded order lists + constructor count), and the hard-coded `default_intent_tools().len() == 21` test at `tools.rs:535-552`. Ground truth: voice-help (67e3d82c) touched 22 source + 3 test files, 13 of them wiring.
  - Second entry points: only **3** `dispatch_*_resolved` fns (maths, waste, lights) — the "six" was wrong on Aug 30 too. The substance is understated: `llm_fallthrough::dispatch_resolved` (`:234-290`) fans out to **15 per-variant entry points across 12 skills**; `dispatch_play_spotify` and `dispatch_help` are reachable only from the fallthrough.
  - `claims_via_regex`: still no production read; 3 test reads (new: `skills/courtesy.rs:106`); 30 writes (16 production manifests + 14 tests). Its own doc (`skill.rs:260-267`) already says "declarative only".
  - `scoped_extract.rs` (03, done) shares only the LLM call; it did not touch the enum/demux/prompt-list surface. Its header doc is stale (omits control_lights, says others "still carry their copies").
  - New since Aug 30: prompt+tools are assembled in **two** places — registry-derived `LlmAggregate::from_registry` (production aggregator) vs hand-kept `default_intent_prompt`/`default_intent_tools` (CLI, corpus replay, help, and since 09-21 `GET /mcp/tools`). No parity test between them beyond the help-topic check. The hand-kept list matters more now than when the note was written.

## 2026-09-28 — Decision (Maz) + ready-for-agent units

**Narrow first slice.** Two units, strictly serial, each its own commit. Out of
scope and still parked on-touch (trigger = next new skill): the per-skill module
seam, `dispatch_resolved` as a trait method, `claims_via_regex`, `HANDLED_TOOLS`.

**Design call recorded (Claude, 2026-09-28, verified against HEAD 7f5db32a):
delete `Command`, keep `ResolvedPlayable`.** `ResolvedPlayable::` is matched in 35
files, 30 of them orchestrator skills; `Command` is used only inside
`radiobox-voice` (`tools.rs` 62, `types.rs` 42, `resolve.rs` 26 sites) plus
`skills/maths/parser.rs`. So collapsing onto `ResolvedPlayable` leaves the
orchestrator skills untouched. Neither enum's serde form is persisted anywhere
live (only an archived May results JSON), so variant names are free; keep
`ResolvedPlayable`'s (`LiveStation`, `Audio`, `Playback`) since those are what
the 35 files already say.

### 04-A — parity test between the two prompt/tool assembly paths
- Surface: `radiobox-common/src/skill_prompts.rs:992` `default_intent_prompt` /
  `:1012` `default_intent_tools` (hand-kept; CLI, corpus replay, help,
  `GET /mcp/tools`) vs `skills/llm_fallthrough.rs:84`
  `LlmAggregate::from_registry` (production aggregator).
- Add a test that builds the production registry (the same `.skill(...)` list
  `server.rs` registers) and asserts the two paths advertise the same tool-name
  set and the same prompt fragments, in the same order.
- If it is red on first run, that drift IS the finding: fix the hand-kept list
  where it is plain drift; where a difference is deliberate, put it in an
  explicit allow-list in the test with a one-line reason each. If a difference
  would change what the production aggregator sends to the LLM, stop and
  escalate — do not change production prompt content in this unit.
- Retire the hard-coded `default_intent_tools().len() == 21` assertion
  (`voice/src/tools.rs:535-552`) if the parity test subsumes it.
- Fix the stale `scoped_extract.rs:9-12` header (omits control_lights, says
  others "still carry their copies").
- Mutation proof: drop one tool from `default_intent_tools` → parity test red.

### 04-B — delete `Command`; `resolve` becomes entity resolution on 3 variants
- `tool_call_to_command` (`voice/src/tools.rs:53`) returns an unresolved wrapper
  (e.g. `ParsedCommand { playable: ResolvedPlayable, heard_text }` — name is the
  implementer's call) instead of `Command`. `heard_text` moves out of every
  variant into the wrapper (it is already on `ResolvedCommand`).
- `resolve` (`resolve.rs:49`) keeps its signature shape
  (`ParsedCommand -> Result<ResolvedCommand>`) but only touches the three
  variants that do work: `LiveStation` (station name → id, same
  `VoiceError::UnresolvedEntity { kind: "station", tool: "play_live_radio" }`
  error byte-for-byte), `WasteCollectionQuery` (lowercase), `ControlLightsZoneSet`
  (trim + lowercase zone, description verbatim). Everything else passes through.
  The wrapper/`ResolvedCommand` split keeps the typestate: the orchestrator can
  still only receive a resolved command.
- Follow-on sites: `Command::heard_text`, `lib.rs:60-82` `intent_kind`,
  `eval.rs:363` `describe`, `skills/maths/parser.rs` (builds `Command` values),
  `skills/shared.rs:82` `activation_args_for`, `assembly_snapshot_tests.rs`.
- **Stop and escalate** if `Command`'s serde form (`tag = "tool"`) turns out to
  reach a span, log line, corpus file or wire body — turn-audit / Loki joins
  depend on span field shapes.
- Tests: existing resolve tests keep their assertions; add one per pass-through
  proving it is untouched, and one per working arm. Corpus replay
  (`make test-local`) must be unchanged.
- Expect ~130 edits concentrated in `radiobox-voice`; the orchestrator skill
  files should be untouched apart from imports.

Gate for both: `make test-local` alone (not concurrent with another gate), then
`make deploy-vm` + `make test-all` after 04-B. Orchestrator-only change → Pi
needs `update-pi` from a clean workspace; hand that to Maz.

### 2026-09-28 — scratch-loop (opus-implementer + adversarial-critic): 04-B landed

- **Done:** the 21-variant `Command` enum (with `tool_name()`/`heard_text()`) is deleted. Replaced by `ParsedCommand { playable: ResolvedPlayable, heard_text: String }` (Debug/Clone/PartialEq, no serde; a `LiveStation` holds the spoken station name until `resolve`). `tools::tool_call_to_command` builds `ResolvedPlayable` directly. `resolve(ParsedCommand)` now does entity resolution on 3 arms only: `LiveStation` (same `UnresolvedEntity{kind:"station", tool:"play_live_radio"}` error), `WasteCollectionQuery` (lowercase stream), `ControlLightsZoneSet` (trim+lowercase zone, description verbatim); everything else passes through.
- **Files:** `crates/radiobox-voice/src/{types,tools,resolve,lib}.rs`, `crates/radiobox-orchestrator/src/skills/maths/{parser,skill}.rs`, `design/DESIGN.md` (listen pipeline: `ParsedCommand → resolve → ResolvedCommand`).
- **Escalation check (serde `tag = "tool"`):** no span/log/corpus/wire body serialises `Command`; proceeded.
- **Tests added:** `resolve::tests::resolve_unresolved_station_error_is_byte_identical`, `resolve_waste_stream_is_lowercased`, `resolve_lights_zone_is_trimmed_and_lowercased_description_verbatim`, `pass_through_{audio,list_episodes,search,playback,now_playing,add_to_shopping_list,start_timer,cancel_timer,pause_timer,resume_timer,extend_timer,query_timer,stop_everything,weather_query,play_spotify,calculate,convert,help}` (mixed-case/padded inputs); `tools::tests::every_tool_carries_heard_text_verbatim_into_the_wrapper`, `play_spotify_maps_every_field`. Existing resolve/tools tests kept their assertions.
- **Mutation testing:** 6 mutations (waste lowercase removed, zone trim removed, stray `Search` trim, `heard_text` trim, station-error tool name ×2 tests) all went red; files restored byte-identically.
- **Gate:** `make test-local` exit 0 (second run; first reddened only on the size gate — tools.rs now 1160 lines, 2 under its limit). Corpus replay, near_miss_lights, help_closed_loop, eval_corpus green; `cargo check --workspace --all-targets` clean.
- **Notes:** one standalone flake of `router_tests::index_probe_tests::confident_match_confirmation_speaks_the_title_not_the_pid` (unrelated path, green in both gate runs). `dispatch_maths_command`'s unreachable non-maths error now prints `ResolvedPlayable` Debug.
- **Deferred:** `make deploy-vm` + `make test-all` not run (not requested in this loop); Maz's `update-pi` from a clean workspace.
