# Spotify skill: unknown_entity on resolvable track; validation error on bare "play spotify"

Status: DONE — deployed and verified deployed 2026-08-02 (reconciliation pass): 77f7313 and 14ece17 are both ancestors
of the Pi's running orchestrator image (`radiobox-orchestrator:debian-bookworm-34a754f`).

## Comments

- 2026-07-25 (sonnet implementer): **F6 done** as OpenSpec change
  `openspec/changes/spotify-search-fallback-ladder/`. Diagnosed via Loki:
  FAILED turn `9ab74a74` ("play music fashion film on spotify", no artist)
  → scoped extraction yielded `track="music fashion film"` only →
  `search_structured`'s single field-filtered attempt (`track:"music
  fashion film"`) returned an empty tracks page → `NoResults` →
  `unknown_entity`. The same track played fine 19 minutes later
  (`cdbef4f0`, "...by charli xcx") — proving the content was resolvable,
  just not via the strict field-filtered query. Fix:
  `SpotifyClient::search_structured`
  (`crates/radiobox-orchestrator/src/spotify/search.rs`) now retries once
  with a free-text rendering of the same fields (plain words, no `field:`
  qualifiers, no quoting) against the same `type=` when the structured
  attempt comes back Empty; skipped when the free-text rendering would be
  identical (artist-only/playlist/show/freeform searches, already bare).
  Also fixed the observability gap noted in the diagnosis step: every
  search attempt now logs one greppable line (`target: "spotify"`, event
  `spotify search attempt`, fields `rung`/`q`/`types`/`hit`) for the
  nightly audit (issue 06). Rejected a third raw-`heard_text` rung
  (recorded in the proposal) — the already-extracted, filler-stripped
  fields are cleaner input than the raw utterance. 4 new wiremock tests in
  `crates/radiobox-orchestrator/src/skills/spotify_search_fallback_tests.rs`
  (F6 replay red→green verified by stashing the implementation; the
  structured-hit/both-empty/bare-play-unaffected tests are regression
  guards). `cargo test -p radiobox-orchestrator` green (full crate, no
  regressions), `make test-local` green (exit 0),
  `openspec validate spotify-search-fallback-ladder --strict` clean. Not
  yet applied to main specs or archived — and `make test-all` (Fusion VM
  leg) not yet run, per repo convention that only a human/orchestrator
  calls a change fully done.

- 2026-07-25 (sonnet implementer, critic follow-up): **Blocker fixed** —
  `build_freetext_query` didn't mirror `build_search_query`'s
  `show`-dominance short-circuit, so a `show`-dominant query with a stray
  secondary field (e.g. a hallucinated `artist`) could send a garbled
  free-text `type=show` search and risk matching a DIFFERENT show,
  playing its latest episode as a wrong-content state change. Fixed by
  mirroring the short-circuit (and excluding `show` from the non-
  short-circuited field loop, matching the structured builder exactly);
  corrected the doc comment, which previously asserted a safety property
  the code didn't have. Verified red by reverting just the short-circuit
  mirror: `show_dominant_stray_field_structured_miss_sends_no_second_search`
  failed with wiremock reporting 2 matched requests against an
  `.expect(1)` mock — the exact garbled-query symptom. Also added
  `album_freetext_hit_plays` and
  `track_with_misheard_artist_both_rungs_miss_returns_existing_error`
  (ladder coverage was track-only), and corrected `proposal.md`'s
  "quoting" mischaracterisation of the structured/free-text divergence
  mechanism (it's whether `build_search_query` emits the field via
  `push_field` at all, not quoting per se). 7/7 tests green in
  `spotify_search_fallback_tests.rs`, `cargo test -p radiobox-orchestrator`
  (full crate) green, `make test-local` re-run exit 0,
  `openspec validate spotify-search-fallback-ladder --strict` clean.
  `tasks.md` section 4 records the fixes. Still no commit; `make test-all`
  still pending, per repo convention.

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): **F10 done**
  as OpenSpec change `openspec/changes/spotify-bare-play-resume/`. Bare
  "play spotify" (empty StructuredQuery) now: warm resume via
  `SpotifyClient::resume()` → cold replay of `ServerState::last_spotify`
  through a new shared `lookup_device_and_play` helper (same reclaim-on-
  device-miss + drift-recovery-on-transfer-500 machinery as the entity-ful
  path, per the spotify-speaker-reclaim spec — critic blocker fixed with
  red→green reclaim/drift tests) → only when neither is available, the
  prompt-for-target speaks as a ClarificationKind::RepeatThat SUCCESS
  outcome, not `outcome=validation` + tts.error. 7 wiremock tests incl.
  empty-body warm-resume matcher. Accepted limitations recorded in the
  proposal: last_spotify staleness (position-0 replay, never expires),
  clarify branch depends on follow-up capture (issue 02), and
  `resume_spotify` (playback_ops) still lacks reclaim — pre-existing gap,
  documented not fixed. make test-local green ×3.
- **F6 remains open** (unknown_entity on resolvable track): needs the Loki
  diagnosis step (compare turns 9ab74a74 vs cdbef4f0 intent args) before
  the search-ladder fix — next loop iteration.

## Problem

Two spotify-skill failures on 2026-07-24, both ending in a spoken error:

- F6 `9ab74a74` 17:59:38 — `play music fashion film on spotify.` (scoped
  gemma intent, skill=spotify, claimed route) → `orch.recv
  outcome=unknown_entity ok=false` + `orch.tts.error`. The same track was
  found and played 19 minutes later from `playing music fashion film by
  charli xcx.` via the aggregator path (`cdbef4f0`, 18:18:11) — so the
  entity WAS resolvable; the first attempt's extraction/search failed.
  Diagnose which: compare the two turns' intent output (tool args) in Loki
  (`|= "9ab74a74"` vs `|= "cdbef4f0"`) — likely the scoped call searched
  title-only ("music fashion film") where the working turn had artist too,
  and search gives up instead of falling back to a broader query.
- F10 `46b8ec0c` 20:42:41 — `play spotify.` → claimed by spotify skill →
  `orch.recv outcome=validation ok=false` + spoken error. Bare "play
  spotify" is a reasonable ask; the skill should resume the last/active
  Spotify session (librespot), or if none exists, ask what to play — not
  reject with a validation error.

## Direction

1. F10 first (small, self-contained): map entity-less play to
   resume-session; no session → clarification prompt, not error TTS.
2. F6: reproduce the failing search with the logged entity, then fix the
   fallback ladder (e.g. title-only search retry without quotes/with artist
   from context, or pass the raw utterance to search when structured
   extraction yields a low-hit query).

Note the librespot session-drift scratch
(`.scratch/librespot-connect-session-drift/`) — F10's resume path may
interact with it; check its Status before building on session state.

## Acceptance (TDD)

- Failing test: entity-less spotify play with an active session resumes; no
  session → clarification, not `validation` error.
- Failing test: F6's extracted query resolves (mock search at the resolver
  boundary with the real response shapes).
- `make test-local` then `make test-all`.
