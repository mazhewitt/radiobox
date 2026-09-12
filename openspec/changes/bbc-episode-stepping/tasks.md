## 1. Resolver — cursor on the listing (vm, TDD, resolver ships first)

- [x] 1.1 `programmesRoute.ts` / `episodeMemory.ts`: each listing entry
      carries `last_played_at` (RFC 3339 from the memory record, `null` when
      never played); unit test on the More or Less fixture with a seeded
      memory asserts the field on a played entry and `null` elsewhere, and
      that `edition_of` filtering keeps it
- [x] 1.2 `make test-local` (resolver) green; `make deploy-vm`; in-container
      version check; curl `GET /programmes/b006qshd/episodes` on the VM and
      confirm `last_played_at` is present on the episode 01's e2e seed played
      — **2026-09-12:** deployed `radiobox-resolver:debian-trixie-6052d41-dirty-*`
      + orchestrator image of the same tag, both healthy; the VM listing showed
      `last_played_at = 2026-09-11T23:45:43Z` on `m00316yd` (01's e2e seed) and
      `null` on every other entry.

## 2. Orchestrator — shared selector module (mac-studio, TDD)

- [x] 2.1 Create `episode_selector/{mod,date}.rs` by moving `Direction`,
      `EpisodeSelector`, `SelectErr`, `classify_episode_selector`,
      `select_episode`, `parse_relative_date`, `is_relative_date_token` and
      their tests out of `spotify/`; `spotify/mod.rs` re-exports; `cargo test
      -p radiobox-orchestrator spotify` green with no test edits beyond `use`
      lines
- [x] 2.2 `Numerals::{Accept, Reject}` on `classify_episode_selector` and
      the `older` / `earlier` / `newer` direction words; unit tests: BBC
      rejects `3` / `second` / `first` as `Unrecognised`, Spotify still
      accepts them, both classify `older` → Prev and `newer` → Next,
      `latest` → `AbsoluteOrdinal(1)` on both
- [x] 2.3 `SelectableEpisode` trait + `DayPrecision`; `select_episode`
      generic over it; `impl` for Spotify `EpisodeMeta` (coarse precision
      preserved) and for `resolve::Episode` (`published_at` → date, never
      coarse); tests: the existing Spotify date cases unchanged, plus a
      resolver-`Episode` date case and a missing-`published_at` entry that is
      skipped rather than matched

## 3. Voice crate and tool surface (mac-studio)

- [x] 3.1 `Command::PlayAudio { episode }` / `ResolvedPlayable::Audio { name,
      episode }`; `tool_call_to_command` picks `episode` (trimmed, empty →
      None); `resolve` passes it through; all match sites updated;
      `cargo build --workspace` green; voice unit test for a `play_audio`
      call with and without `episode`
- [x] 3.2 `play_audio_schema` gains optional `episode` with the verbatim-token
      description; shared `BBC_EPISODE_RULE` included by `BBC_PROMPT_FRAGMENT`
      and by `BBC_SCOPED_SYSTEM_PROMPT` (moved into `radiobox-common` beside
      the fragment); schema-parity test (`http_tool_schemas` / `GET
      /mcp/tools`) green; a unit test pins that both prompts contain the rule
- [x] 3.3 `http/tools.rs`: `PlayAudioArgs.episode`; classified with
      `Numerals::Reject` and passed to `execute`; MCP contract test for
      `play_audio` with `episode: "previous"` returning `result.episode_pid`
      of the older neighbour (wiremock resolver), and a miss returning HTTP
      404 `unknown_entity`

## 4. Orchestrator — selection planner (mac-studio, TDD)

- [x] 4.1 `resolve::Episode.last_played_at` + `resolve::playback_state`
      typed read of `state` / `programme_id` / `episode_pid`; pure
      `episode_play::cursor_for(programme_id, state, listing) ->
      Option<pid>` with unit tests for the three rules of design D2 (playing
      item of this programme wins; otherwise greatest `last_played_at`;
      none → None; a playing item of another programme is ignored)
- [x] 4.2 Pure `episode_play::select_for(selector, cursor, edition_listing,
      today) -> Selected::{Play(ep), AskBeforeNewest{before}, Miss(reason)}`;
      unit tests for every spec row: previous/next neighbours; heard
      neighbour not skipped; step off the older end → Miss; no cursor → Miss;
      next on newest with a `before` → Ask; next on newest as the only
      edition item → Miss; date on-or-before nearest; date older than the
      listing → Miss
- [x] 4.3 `on_demand::execute(.., selector)` + `plan_selected_episode`:
      Tier 3 + selector → `EpisodeMiss`; listing failure → today's
      no-selector path; edition listing via `edition_of=<cursor>` (newest
      entry's edition for a cursor-less date); `EpisodePlan::Play.named`;
      `EpisodeAsk.kind = BeforeNewest`; `PlayOutcome::EpisodeMiss`; span
      attrs `episode.decision = "step" | "miss"` + `episode.miss_reason`;
      wiremock tests on the `execute` path for step, miss, Tier 3 miss and
      listing-failure fail-open
- [x] 4.4 `dispatch_audio`: `EpisodeMiss` speaks "I couldn't find that
      episode." and returns `UnknownEntity`; `BeforeNewest` ask uses the
      prompt "That's the newest one. The one before is <title>, shall I play
      it?" with no `on_dismiss`; a channel that cannot ask returns the miss;
      confirmation for a named play is "Playing <programme>, <title>[, from N
      minutes in]"; tests in `bbc_tests.rs` for each, including the
      window's "yes" re-entry playing the `before` pid and "no" playing
      nothing
- [x] 4.5 Stepped-to play is recorded (`record_last_bbc` with the envelope's
      pid) so the next step anchors on it; test: two consecutive steps with
      the wiremock `/state` reflecting the first play land two positions
      below the original cursor

## 5. Orchestrator — bare phrases and the scoped-call helper (mac-studio)

- [x] 5.1 `skills/scoped_extract.rs` with `scoped_extract(skill_id,
      system_prompt, tools, text)`; bbc.rs uses it and keeps only its
      clarify/failure policy; `voice_intent_spans` test and bbc clarify
      tests green; bbc.rs line count lower than before the change
      (`scripts/check-source-file-size.sh` passes without a baseline bump)
- [x] 5.2 `STEP_PATTERNS` claim arm gated on `current_provider == Bbc` and
      `last_bbc = OnDemand { programme_id: Some }`; dispatch routes the
      `bbc-step` claim to `dispatch_episode_step(ctx, programme_id, direction)`
      with no candidate resolution; claim tests: claimed with BBC on-demand
      current, not claimed with Spotify current, not claimed with BBC live
      current, not claimed for the bare verb "next"; dispatch test plays the
      older neighbour by pid via wiremock
- [x] 5.3 `sounds/manifest.toml` `Entry.episode` expectation + eval
      comparison; new Piper-synthesised fixtures `play-the-previous-more-or-
      less.wav`, `play-last-saturdays-more-or-less.wav`,
      `play-more-or-less-from-yesterday.wav`, `play-the-one-before.wav`,
      `play-the-next-more-or-less.wav` with rows (`episode = previous` /
      `last saturday` / `yesterday`, and the bare form with `tool =
      play_audio`); run the live voice eval against the laptop Ollama and
      record the pass/fail per row in this file
      — **Amended during apply:** the bare row ships as `tool =
      playback_control`, `action = previous`, no `episode`: the live model
      classifies "play the one before" as a playback verb, and design D6 never
      shows the bare phrase to the model in production (regex claim), so a
      `play_audio` expectation would gate the voice path on behaviour we do
      not want. Selector extraction is pinned by the four named rows.
      — **Live eval 2026-09-12** (`gemma4:e4b-nvfp4`, laptop Ollama): 78/87 =
      89.7 % (floor 0.80). New rows: play-the-previous-more-or-less PASS,
      play-last-saturdays-more-or-less PASS, play-more-or-less-from-yesterday
      PASS, play-the-next-more-or-less PASS, play-the-one-before PASS.
      Pre-existing failures, untouched by this change: play-today,
      play-the-kitchen-cabinet, play-the-news, play-the-news-quiz,
      play-station-xyzzy, play-six-music-album, play-the-radio-4,
      hey-jarvis-play-spotify; ignored `prod_case_miles_david_refuses_loose_ends`.

## 6. Integration and close-out

- [x] 6.1 `deploy/satellite/tests/episode-stepping-e2e.sh` wired into
      `deploy/test-all.sh`'s VM leg: seed (reset memory, play newest by pid,
      stop); (a) `/say "play the previous more or less"` → `/state.episode_pid`
      equals the second same-edition listing item and the confirmation names
      it; (b) voice "play the one before" → the third item; (c) `/say "play
      the next more or less"` from the newest → window opened, "yes" plays
      the item before the newest; record the pids observed in this file
      — **Amended during apply:** leg (c) runs over the voice channel
      (`/listen` with `play-the-next-more-or-less.wav`, then `followup-yes.wav`)
      because `/say` cannot open a follow-up window (`Channel::Say` degrades an
      ask to the miss, task 4.4); legs (a) and (b) are as written.
      — **Observed 2026-09-12 (VM, after the play-envelope fix below):** seed
      cursor newest=`w3ct9997`; (a) `/say` → `w3ct9996` "Playing More or Less,
      Is every card shuffle unique?"; (b) voice "play the one before" →
      `w3ct9995` "Playing More or Less, Do Germans really take 19.5 days of
      sick leave per year?"; (c) voice "play the next more or less" on the
      newest → window 12 s, "yes" → `w3ct9996`. Re-run green after the
      final deploy (same pids). The first run failed leg (b):
      the resolver's `/play` and `/play/chosen` responses carried no
      `programme_id` / `episode_pid` (only `/state` did, although the shipped
      episode-navigation spec requires both), so `last_bbc` never held a
      programme id and the bare-phrase gate could not open; the same gap meant
      01's cold resume-by-pid never fired in production. Fixed in the resolver
      (responses now carry the identity), backfilled orchestrator-side from the
      chosen candidate for old resolvers, and `LastBbc` gained
      `programme_title` because the envelope title is the bare episode title.
- [x] 6.2 `make test-local` green; `make deploy-vm`; `make test-vm` green
      (note the known `/resolve` nonsense-brand flake if it recurs); measure
      the stepping turn's added latency on the VM (listing + `/state`, cached
      and cold) and record it here
      — **2026-09-12:** `make test-vm` green (24 ✓, no flake). `make test-local`:
      every cargo / vitest / satellite / shell suite green; the run's only
      failures were `deploy/_lib/tests/test_whatsapp_pair*.py` subprocess
      20 s timeouts (and three librespot-driftwatch timing asserts) while a
      concurrent `deploy-vm` image build was loading the laptop — re-run
      quiet, the driftwatch tests pass and one pairing test
      (`test_creates_pairing_flag_before_restart_and_leaves_it_on_success`)
      still times out only when run with its siblings, passing alone in 2.4 s
      twice. Untouched by this change (`deploy/scripts`, `deploy/_lib` have
      no diff); pre-existing isolation flake, left for its own fix.
      — **Latency (VM, `/say`, whole turn incl. scoped intent + TTS):**
      stepping turn cold 7.3 s (intent 0.6, TTS 3.1 → non-speech ≈ 3.7 s),
      stepping turn with the 60 s listing cache warm 8.1 s (intent 0.5, TTS
      5.2 → non-speech ≈ 2.4 s), plain "play more or less" 4.0 s (TTS 1.5 →
      non-speech ≈ 2.4 s). The selector adds ≈ 1.3 s cold (feed fetch +
      `/state`) and ≈ 0 s cached; the rest of the gap is the longer
      confirmation sentence in TTS.
- [x] 6.3 Critic review of the diff against the delta specs; every finding
      addressed or dismissed in the conversation
      — **2026-09-12:** adversarial critics ran after each task group (with a
      fix round each), once over the whole change, and once over the late
      play-envelope fix. Fixed: the inert edition-filter and dispatch-selector
      tests (group 4), the inert resume-on-step and "latest" exemption tests,
      the bare-phrase title-after-seek ordering, the eval-harness loosening
      (reverted), the bare-phrase listing-failure policy (now fails open per
      spec), the "yes" pre-check on fallback-less windows, and the cold
      resume-by-pid label (now `LastBbc::programme_label()`; verified on the
      VM: "Resuming More or Less", `/play/chosen` by pid). Dismissed on the
      record: the crate-wide `cargo fmt` churn (kept; can be split into its
      own chore commit at commit time), the skill_prompts baseline bump (the
      prompt move was mandated by D5), the bare corpus row expected as
      `playback_control/previous` (production never shows the phrase to the
      model), and the `is_yes_no_offer` widening (no delta spec; behaviour is
      strictly more deterministic on one-candidate windows). Follow-up noted,
      not done: the legacy Tier 3 cold-resume fallback still re-resolves by
      `station_or_title`, which may be the compound envelope title.
- [x] 6.4 Update `.scratch/bbc-episode-navigation/README.md` (02 → shipped,
      03 inherits the selector module, `last_played_at` and the named
      confirmation) and delete `02-stepping-selector.md`; add the debt 03
      note that bbc.rs now uses `scoped_extract` (seven skills remain)
