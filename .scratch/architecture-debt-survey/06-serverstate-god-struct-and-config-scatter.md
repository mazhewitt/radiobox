# Orchestrator: ServerState is a 37-field god struct; Config doesn't answer "how is this box configured"

Status: ready-for-human (parked 2026-09-28 — re-verified 2026-09-27: ServerState 40 pub fields / 46 direct-access files, 21 env reads outside Config, third resolver-error mapper; `waste_schedule` is a verified-dead field and a free deletion any loop may take. Not yet given a go/no-go; pairs naturally with 04 (both are orchestrator registration/config surface) — decide them together) — was: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
Reported: 2026-08-30
Reporter: architecture-debt survey (Claude, improve-codebase-architecture skill)
Severity: high (blocks skill-level testing; graphify god node)

## Problem 1: ServerState

`crates/radiobox-orchestrator/src/server.rs:32-183` — 37 `pub` fields, 11 of
them shared-mutable (`RwLock`/`Mutex`/`Atomic`: `last_playback`,
`current_provider`, `last_bbc`, `last_spotify`, `schedule_cache`,
`whatsapp_inbound_lru`, `inbound_last_seen_at`, `health_cache`, three warmup
fields). ~32 files reach into fields directly; everything is `pub`, so there is
no seam. `OrchestratorContext` (`skills/mod.rs`) is documented "keep it narrow"
but just wraps `Arc<ServerState>`, so every skill can touch every handle — and
every skill test needs a full ServerState. Constructor `new_with_lights`
(server.rs:411-710) is ~300 lines of wiring. Graphify agrees: `ServerState` is
a 48-edge god node.

Internal smells: `waste_schedule` coexists with `waste_loader_registry` "for
code that still reads the raw calendar"; `lights_runtime` is duplicated on
ServerState AND the skill instance because two dispatch paths need it.

## Problem 2: env reads scattered past Config

`config.rs` (713 lines) is the intended home, yet env vars are read at 15+
other call sites: `eq.rs:64-81` (5 vars), `ranking.rs:84-92` (3),
`on_demand.rs:238`, `server.rs:687,697`, `health.rs:51`,
`weather_client.rs:164,371`, `client.rs:15`, `spotify/mod.rs:63`,
`ranker_probe.rs:176`, `radiobox-voice/src/types.rs:39,41,67`,
`skills/weather/clock.rs:22` (a test hook wired through a production env read).
"What is this box configured to do" is answered by grep, not by Config.

## Deepening opportunity

Start with the co-varying playback fields: group `current_provider`/`last_bbc`/
`last_spotify`/`last_playback` behind one `PlaybackMemory` type with methods
instead of four public locks — that's the cluster most files poke at. Fold
stray env reads into Config on touch (shrink-on-touch compatible; no big-bang
needed). Note `http/errors.rs`'s four error vocabularies with bidirectional
converters (`app_error_to_skill_failure`, `skill_failure_to_app_error`,
`map_voice_error`, `map_resolver_error*`, plus `PlaybackOpsError` whose Display
strings are a TESTED wire contract) belong to the same cleanup family.

## Comments

- 2026-09-27 (Claude, re-verification against HEAD 5ccc7d8f): **still valid and worse on every count.**
  - `ServerState` (`server.rs:32-171`): **40 pub fields** (was 37; new: `aggregator_warm_prefix`, `tool_call_probe`, `a10_state`, all `/health`-read probe state). Same 11 directly lock-bearing fields; ~15 counting `Arc<…RwLock…>` wrappers (`ranker_probe`, `tool_call_probe`, `a10_state`, `conversation`).
  - Direct field access: **46 production files** (was ~32), ~240 sites; `ctx.state.<field>` in 20 files / 58 sites. Most-poked: `current_provider` ~63, `config` ~61, `conversation` ~43, `spotify_client` ~43, `last_bbc` ~25. `OrchestratorContext` still says "keep it narrow" and still wraps `Arc<ServerState>`. `new_with_lights` is `server.rs:477-784` (~308 lines); `server.rs` is 1049 lines (was 952).
  - **`waste_schedule` is now a dead field**: read nowhere in `src/` or `tests/`; only the constructor writes it (`:614`, `:630`, `:757`). Its doc comment ("for code that still reads the raw municipal calendar") is stale. `with_waste_loader_registry` (`:452-465`) uses `Arc::get_mut` and panics if the Arc was already cloned. Lights duplication holds (`ServerState.lights_runtime` + `ControlLightsSkill.runtime`); `current_provider`'s Arc is also handed to `SpotifySkill::new` — same pattern.
  - Env reads outside `config.rs`: **21 sites in library code, ~26 vars**, plus 7 in binaries. `eq.rs` grew to 6 (`RADIOBOX_A10_UNREACHABLE_PLAYS`). Full list: eq.rs ×6, ranking.rs ×3, on_demand.rs:362, server.rs:762/772 (warmup), health.rs:51, weather_client.rs:168/383, client.rs:15, spotify/mod.rs:64 (2 vars), ranker_probe.rs:297 (2 vars), skills/weather/clock.rs:22 (test stub read in prod), radiobox-voice/src/types.rs:39/41/71. `config.rs` is 728 lines / 44 pub fields / 49 own env reads; nothing moved into it since Aug 30 (only `Config::test_default()` was added).
  - Error vocabularies hold. `errors.rs` (533 lines) has `app_error_to_skill_failure` :168, `skill_failure_to_app_error` :196, `map_voice_error` :350, `map_resolve_error` :376 (a third resolver mapper the note missed), `map_resolver_error_for_skill` :511, `map_resolver_error` :516. `PlaybackOpsError` lives in `playback_ops/mod.rs:19-34` (not errors.rs); its Display strings are pinned by `error_display_strings_match_mcp_contract`.
  - No `PlaybackMemory`-style grouping exists; `last_playback` / `current_provider` / `last_bbc` / `last_spotify` / `schedule_cache` are still five separate top-level locks.
