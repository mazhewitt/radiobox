# Orchestrator: ServerState is a 37-field god struct; Config doesn't answer "how is this box configured"

Status: done (2026-09-30 — all outstanding gates passed: `make test-all` EXIT=0 on 2026-09-30 (deploy-vm + VM e2e green with this code in) and Maz's Pi `update-pi` from the clean default workspace at cbf6b162 (Pi up and working, `make verify-pi` EXIT=0)) — was: code landed 2026-09-28 (06-A, 06-B, 06-C), VM gate (deploy-vm + test-all) + update-pi outstanding — was: code landed 2026-09-28 (06-A, 06-B), 06-C + update-pi outstanding — was: code landed 2026-09-28 (06-A only), 06-B / 06-C + update-pi outstanding — was: ready-for-agent (decided 2026-09-28, Maz — narrow first slice: units 06-A delete `waste_schedule`, 06-B `PlaybackMemory`, 06-C orchestrator env reads into Config; error vocabularies + the rest of ServerState stay parked on-touch. Run AFTER 04-B, strictly serial) — was: ready-for-human (parked 2026-09-28 — re-verified 2026-09-27: ServerState 40 pub fields / 46 direct-access files, 21 env reads outside Config, third resolver-error mapper; `waste_schedule` is a verified-dead field and a free deletion any loop may take. Not yet given a go/no-go; pairs naturally with 04 (both are orchestrator registration/config surface) — decide them together) — was: ready-for-human (triaged 2026-09-13) — a refactor programme, not a bug: needs a go/no-go and a sequencing call against `SURVEY.md` before any of it is dispatched. Note 03 is now half-done and loop-able; the survey's cross-cutting observation (pure decision core + thin driver) is the pattern the `bbc-episode-*` changes used for `decide_episode_play` / `episode_step` / `episode_topic`, so 05 has fresh in-repo precedent.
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

- 2026-09-28 (scratch-loop, opus-implementer + adversarial-critic): unit 06-A landed.
  Deleted the unused `pub waste_schedule` field from `ServerState` (its doc comment and
  the literal entry), trimmed the stale "stays alongside it" note on
  `waste_loader_registry`, dropped the now-unused `WasteSchedule` import. The startup
  `waste_schedule::load_for_year(...)` + missing-year warning are kept (spec requires
  both); the schedule is now moved into `EmbeddedYamlLoader::new` instead of cloned.
  File: `crates/radiobox-orchestrator/src/server.rs` only. Tests added: none (pure
  field deletion, no behaviour change); mutation test: n/a (0 mutations, all red).
  Evidence nothing read it: `cargo build -p radiobox-orchestrator --all-targets` clean;
  `--lib waste_collection` 61 passed; `waste_collection_mr_green_e2e` 5 passed. Gate:
  `make test-local` exit 0. Deferred: `make test-all` (Fusion VM) not run (planned
  after 06-C); `cargo clippy -D warnings` red on pre-existing lints in untouched crates
  (`radiobox-common/src/skill_prompts.rs:914` empty line after doc comment,
  `radiobox-asr-client/build.rs:13` deprecated `tonic_build` `compile`);
  `with_waste_loader_registry` `Arc::get_mut` panic untouched. 06-B, 06-C next.

## 2026-09-28 — Decision (Maz) + ready-for-agent units

**Narrow first slice**, run AFTER 04-B lands (both touch skill files), strictly
serial, one commit per unit. Out of scope, still parked on-touch: the four error
vocabularies, the rest of ServerState, `new_with_lights`, the lights-runtime
duplication, and the `with_waste_loader_registry` `Arc::get_mut` panic (note it
in the commit if touched, don't fix).

### 06-A — delete `ServerState.waste_schedule` (free)
- `server.rs:126`; written only by the constructor (`:614`, `:630`, `:757` as of
  09-27 — re-grep), read nowhere in `src/` or `tests/`. Delete the field, its
  writes and its stale doc comment. Pure deletion; mutation proof n/a.

### 06-B — `PlaybackMemory`: one type instead of four public locks
- Group `last_playback` (`server.rs:38`), `current_provider` (`:92`, also handed
  as an `Arc` to `SpotifySkill::new`), `last_bbc` (`:97`), `last_spotify`
  (`:100`) behind one `PlaybackMemory` with methods named for what callers do
  (e.g. "record a BBC play", "which provider is current"), not getters per
  lock. `schedule_cache` is NOT in scope (different lifecycle).
- First step, written into this file before any edit: list every call-site
  pattern (~63 `current_provider`, ~25 `last_bbc` sites …) and every place two
  of these fields are written together today. Those multi-field writes become
  single methods.
- Behaviour-neutral: the same lock granularity per operation as today. Do not
  hold a lock across `.await` where today's code does not. If you find an
  existing race between two fields, record it in this file — do not fix it
  silently in this unit.
- May land as two commits (type + `current_provider`; then the other three) if
  one diff is unreviewable. SpotifySkill gets `Arc<PlaybackMemory>` (or a
  narrow handle), not the raw provider lock.
- Tests: unit tests on `PlaybackMemory`'s methods; existing skill tests stay
  green unmodified apart from construction.

### 06-C — orchestrator library env reads move into `Config`
- In scope (re-grep `std::env::var` outside `config.rs`): `eq.rs` ×6,
  `ranking.rs` ×3, `on_demand.rs` ×2, `server.rs` ×2 (warmup), `health.rs`,
  `weather_client.rs` ×2, `client.rs`, `spotify/mod.rs`, `ranker_probe.rs` ×2.
- Out of scope, listed on purpose: binaries (`bin/mock_spotify.rs`,
  `bin/spotify_auth.rs`), `radiobox-voice/src/types.rs` (other crate, no
  `Config`), and `skills/weather/clock.rs:22` (a test hook; moving it is only in
  scope if it becomes an injected clock in <30 lines — otherwise leave it and
  say so).
- Env var names and defaults unchanged, so no deploy template changes. Where a
  test today does `set_var` then calls the reading function, it now builds a
  `Config` instead.
- Test: `Config::from_env` reads each moved var (one table test), plus a
  defaults test.

Gate: `make test-local` alone per unit; `make deploy-vm` + `make test-all` after
06-C. Pi: `update-pi` from a clean workspace, handed to Maz.

- 2026-09-28 (scratch-loop, opus-implementer + adversarial-critic): unit 06-B landed.
  `PlaybackMemory` (`crates/radiobox-orchestrator/src/playback_memory.rs`) groups the
  playback-memory locks; multi-field writes are single methods. Critic retry finding
  fixed: the three BBC success paths (`skills/bbc.rs` execute_resolve_and_play,
  `skills/bbc_step.rs` play_known_episode, `on_demand.rs` execute) wrote now-playing
  then BBC memory back to back; they now go through `PlaybackMemory::record_bbc_play`
  via `http::record_bbc_play` (replaces `record_playback_envelope`; pure helper
  `last_bbc_from_play`; `record_last_bbc` kept as a thin wrapper for the unmodified
  `last_bbc_memory_tests.rs`). Same lock order, never both locks held, none across
  `.await`. Provider switching deliberately stays outside (happens after the spoken
  confirmation) — moving it would be a behaviour change.
  - Paired writes now single methods: `record_spotify_play`, `record_bbc_play`
    (now-playing then BBC memory). **Recorded, not fixed:** neither pair is atomic —
    each takes two locks in turn, exactly as before.
  - Test added: `playback_memory::tests::record_bbc_play_sets_now_playing_and_bbc_memory_without_switching`
    (envelope from the `play/tier1` contract fixture). Red before the method existed;
    mutation testing: 3 mutations all red. Gate: `make test-local` EXIT=0.
  - Critic findings rebutted: none (the one finding was correct and is fixed).
  - Deferred: pre-existing `cargo fmt --check` failures in untouched files
    (`turn_decision.rs`, `turn_decision_tests.rs`, `control_lights/scoped.rs`,
    `llm_fallthrough.rs`, `http_say_shopping_list.rs`, `http_say_timer.rs`); 06-C; Pi
    `update-pi` from a clean workspace, handed to Maz.

- 2026-09-28 (scratch-loop, opus-implementer + adversarial-critic) — 06-C landed.
  - Done: orchestrator env reads moved into `Config` (`config/subsystems.rs`, `SubsystemConfig::from_lookup`). Critic finding fixed: `tests/spotify_mock_e2e.rs` now builds its Spotify client via `ServerState::new(cfg)` (cfg.subsystems.spotify_accounts_base / spotify_api_base pointed at `mock-spotify`, cfg.spotify_token_path at the dummy token), so it exercises the production `.with_endpoints` wiring (server.rs:531-536) instead of copying it; doc header rewritten.
  - Tests: `spotify_mock_e2e.rs::dev_mock_serves_full_play_path_for_every_selection_kind` (rewritten); `tests/health_ollama_probe_config.rs` (new).
  - Mutation: removing `.with_endpoints(...)` → red (`Degraded { refresh HTTP 400 invalid_client }` from real accounts.spotify.com); swapping second arg to real accounts URL → red (`Rejected { status: 404 }`); restored byte-identically (cmp) → green. 3 mutations all red.
  - Remaining env reads (intentional): `client.rs:15` `RADIOBOX_ORCHESTRATOR_URL` (CLI-only callers in main.rs, none build a Config); `skills/weather/clock.rs:22` (not a <30-line injected clock).
  - Gate: `cargo check --workspace --all-targets` ok; `make test-local` EXIT=0.
  - Critic findings rebutted: none (finding was correct and fixed as suggested).
  - Deferred: `make deploy-vm` + `make test-all` for 06-C (and 04's VM gate) not run; Pi `update-pi` from a clean workspace, handed to Maz.
