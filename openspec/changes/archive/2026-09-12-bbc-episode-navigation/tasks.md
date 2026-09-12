## 1. Resolver — episode memory (vm, TDD, resolver ships first)

- [x] 1.1 `episodeMemory.ts`: pure `deriveHeard`, `deriveResumeFrom`,
      `sameEdition` with thresholds as parameters; unit tests at the
      boundaries (89.9 % vs 90 %, 119 s vs 120 s, pid prefix + duration band)
- [x] 1.2 Memory store: load/save `RADIOBOX_EPISODE_MEMORY_PATH` (atomic
      write, prune > 180 d, warn-never-throw); unit test round-trip in a
      tempdir and that a corrupt file loads as empty
- [x] 1.3 Carry `programme_id` + `episode_pid` through `ContentRef` →
      `PlaybackState` for Tier 1 (from the feed guid) and best-effort Tier 3;
      `GET /state` exposes both; unit test on the state snapshot
- [x] 1.4 Hook memory updates to the observers: RAM update on
      `playback-time`; file write on `eof-reached` (position = duration), pause,
      stop, and the next play; the module receives state as a parameter and
      does not import `playback.js`; unit tests with the existing mpv event
      test doubles for each of the four write triggers

## 2. Resolver — listing and play-by-pid (vm)

- [x] 2.1 Refactor `tier1Rss.ts` so feed fetch + item parse (guid, title,
      subtitle, pubDate, duration, enclosure) is one function used by both
      `resolvePodcast` and the listing; existing Tier 1 tests still green
- [x] 2.2 `GET /programmes/:programme_id/episodes` (`programmesRoute.ts`):
      newest-first, cap 50, memory flags joined, optional `edition_of`, 60 s
      cache, 404 `unknown_entity` for a non-catalog id; unit tests against the
      More or Less fixture (mixed editions) incl. the edition filter
- [x] 2.3 Fold `/resolve/chosen` and `/play/chosen` into one handler; add
      optional `episode_pid` to the shared schema; Tier 1 plays the matching
      item, unknown pid → 404 `unknown_entity`; unit tests for both routes
      unchanged + the pid path
- [x] 2.4 `make test-local` (resolver) green; `make deploy-vm`; in-container
      version check; curl the listing on the VM for `b006qshd` and confirm
      `heard: false` everywhere on a fresh memory file

## 3. Deployment (vm, mac-studio)

- [x] 3.1 Ansible: `file` task creating `/var/lib/radiobox/episode-memory.json`
      (`{}` if absent) + `Volume=` line in
      `radiobox-resolver.container.j2` + `RADIOBOX_EPISODE_MEMORY_PATH` in
      `resolver.env.j2`; verify with `make deploy-vm` that the file persists
      across `systemctl restart radiobox-resolver`

## 4. Orchestrator — heard-aware turn (mac-studio, TDD)

- [x] 4.1 `resolve::programme_episodes(cfg, programme_id, edition_of)` client
      + `play_chosen` sends `episode_pid` only when set; wiremock tests for
      both, including the body shape (no extra fields when unset)
- [x] 4.2 Pure `decide_episode_play` in `skills/bbc.rs` with unit tests for
      every row: newest unheard → play from 0; part-heard ≥ 120 s → resume
      + suffix; < 120 s → from 0 no suffix; heard + unheard candidate → ask;
      all heard → announced latest; other-edition items skipped; regression
      pin (newer exists, older part-heard → newer, no mention)
- [x] 4.3 Wire the decision into the Tier 1 dispatch path (`on_demand.rs`
      `DeterministicClear` tier-1 arm + ranked tier-1 winner); listing
      failure/timeout fails open to today's behaviour; span attrs
      `episode.decision`, `episode.resume_from_s`
- [x] 4.4 Confirmation suffix "from N minutes in" (minutes floor; hour form
      ≥ 60 min) + seek after first-playing; unit tests for the phrasing table
- [x] 4.5 The question: `PickFrom` window with one episode candidate,
      prompt "You've already listened to the latest episode. Would you like me
      to find one you haven't listened to?"; `RunAnswer` re-entry plays by
      `episode_pid` (resuming + suffix if part-heard); test with the decider
      fake returning `Answer`
- [x] 4.6 `Clarification.on_dismiss` + executor pre-check honours it →
      "no" plays the latest; windows without it unchanged; tests for both
- [x] 4.7 Routing corpus rows: "yes", "no", "play it anyway", "the latest" in
      the new window; corpus replay green

## 5. Orchestrator — one owner of the cursor (mac-studio)

- [x] 5.1 Delete `LastBbc.position_s` and `refresh_last_bbc_position`; add
      `episode_pid`; cold on-demand resume replays via `play_chosen {
      episode_pid }` and seeks to `resume_from_s` from the episode listing (fetched before the replay — `/state` has no resume point); update the
      wiremock tests in `playback_ops/resume.rs` (the `position_s: 300` seek
      case now comes from the resolver, not memory)
- [x] 5.2 `cargo test -p radiobox-orchestrator` green; grep confirms no
      remaining `position_s` reads on `last_bbc`

## 6. Integration and close-out

- [x] 6.1 `make test-all` legs: (a) play More or Less, seek to 40 %, stop,
      "play more or less" → same `episode_pid`, `mediaTime` ≈ 40 %,
      confirmation contains "from"; (b) seek to 95 %, stop, "play more or
      less" → spoken question, "yes" → `episode_pid` equals the second
      same-edition listing item; (c) "no" → latest plays
      (run 2026-09-12 on the Fusion VM against the live More or Less feed:
      (a) via `/say` → `m00316yd` resumed at 693 s, "Playing More or Less,
      Why are so many ex-prisoners being sent back to prison?, from 11
      minutes in"; (b)/(c) via the voice path, now scripted as
      `deploy/satellite/tests/episode-offer-e2e.sh` and wired into the
      `make test-vm` leg — window opened, "yes" played the offered
      `m0029q4p` "The mistake in Trump's tariff formula", "no" played the
      latest. First run caught an empty `href` on the answer-turn
      candidate that the resolver schema rejects — fixed and pinned.)
- [x] 6.2 Measure the "play more or less" turn latency on the VM before/after
      (cached and uncached listing); record in this file
      (measured 2026-09-12 on the Fusion VM, More or Less `b006qshd`, 2.7 MB
      feed: listing cold 1.37 s, cached 0.8–1.0 ms, `edition_of` on cached
      items 1.1 ms; the Tier 1 `resolve` step inside `/play/chosen` then
      re-fetched the same feed (`resolver.tier1` span 1162 ms) — so a cold
      "play X" paid ~2.5 s of feed fetches; fixed by moving the 60 s feed
      cache into the shared `fetchProgrammeFeed` so listing + play share one
      fetch, leaving ~1.2 s cold / ~0 warm on top of today's turn)
- [x] 6.3 File `.scratch/resolver-zone-state-unmounted/01-…md` for the
      unmounted `radiobox-zone-state.volume` finding
- [x] 6.4 Update `.scratch/bbc-episode-navigation/README.md` (01 → promoted,
      02/03 now build on the shipped listing + play-by-pid) and delete
      `01-heard-aware-play.md`
