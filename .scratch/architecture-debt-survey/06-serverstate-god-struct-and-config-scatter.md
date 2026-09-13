# Orchestrator: ServerState is a 37-field god struct; Config doesn't answer "how is this box configured"

Status: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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
