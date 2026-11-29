# Log what Spotify search returned, not only what was picked

Status: code landed 2026-11-29 (units 1 and 2), Pi deploy + human replay of the 37 November queries into probe-2026-11-29/ outstanding — was: unit 1 landed 2026-11-29; remaining: unit 2 (search_spotify search-only tool) and the after-deploy replay — was: ready-for-agent
Priority: medium (small and inert; it is the data `20` waits for)
Reported: 2026-11-29
Reporter: claude (from the 2026-11-29 Spotify evidence pull for mazda)
Related: `20-kev-verdict-over-the-spotify-shortlist.md`, `04-spotify-side.md` §A (Gate 1), `archive/13-spotify-response-model.md`

## Why

Each Spotify search asks for five results per kind (`spotify/search.rs:201`), plays the
first of the leading kind, and logs only that one (`spotify search attempt … picked_name=…`).
The other candidates, and each candidate's artists, are thrown away unlogged. So the
month of November cannot answer the question that matters for `20`: when the box played
the wrong thing, was the right thing in the list?

Track and album `artists` and `popularity` are already deserialised (ticket 13) and
marked `dead_code` (`search.rs:33-48`, `:88-98`).

## Change

1. On every search attempt that returns anything, log one line, target `spotify`,
   message `spotify search shortlist`, with the rung, the query, and `shortlist` as a
   JSON array: for each candidate `kind`, `name`, `artists` (names), `popularity`,
   `uri`, and `picked: true` on the one that was played. At most five per kind, as
   returned. No behaviour change.
2. A search-only path, so a logged query can be replayed without playing anything:
   check `http/tools.rs` for an existing fit first; otherwise add a `search_spotify`
   tool to the `/mcp/tools` surface that runs the same extraction and both rungs and
   returns the shortlist. It must not touch the player, the provider state or the
   device. (The orchestrator is the only thing allowed to use the Spotify token, so
   this cannot be a script.)

## Tests (failing first)

- With the Spotify mock returning tracks, albums and artists for one query, the log
  line holds every candidate with its artists, and exactly one `picked`.
- An empty result logs no shortlist line.
- `search_spotify` returns the shortlist and makes no call to `/v1/me/player/*`.
- A log-capture test gets its own test binary (a shared one made the 2026-11-10 loop
  red at random).

## After deploy

Replay the 37 search queries logged in November through `search_spotify` on the Pi
(a deploy window is needed; nothing plays) and save the shortlists to
`probe-2026-11-29/`. That is the replay set for `20`.

## Comments

### 2026-11-29 (scratch-loop, opus-implementer + adversarial-critic) — unit 1 landed

Every Spotify search rung that returns at least one candidate now logs one `spotify search shortlist` line (target `spotify`, `rung`, `q`, `shortlist` JSON array). Each candidate has `kind`, `name`, `artists`, `popularity`, `uri`; the played one gets `picked: true`. Order as returned, at most five per kind; an empty search logs nothing. Search, pick and speech behaviour unchanged (41 existing `spotify::search` lib tests pass).

- Code is in the new submodule `spotify/search_shortlist.rs` (`#[path]`, like `phonetic`) because `search.rs` would have exceeded the size gate; it is now 1325 lines.
- Removed the `dead_code` allows on track/album `popularity`/`artists` and `RawArtistRef.name`.
- Artist/playlist/show candidates carry `artists: []`; playlists and shows `popularity: null` (Spotify omits them).
- Tests added: `tests/spotify_search_shortlist_log.rs::shortlist_logs_every_candidate_with_artists_and_one_pick`, `::empty_search_logs_no_shortlist`. Mutation: 2 mutations, all red. Gate: `make test-local` EXIT=0.
- Deferred: unit 2 (`search_spotify` search-only tool) and the Pi replay.

### 2026-11-29 (scratch-loop, opus-implementer + adversarial-critic) — unit 2 landed

`search_spotify` is now a search-only tool on `/mcp/tools`: it runs the same extraction and both rungs and returns every rung's shortlist, never touching the player, provider state or device. It is MCP-only: never shipped to the voice model (`skill_prompts::mcp_only_tools()`).

- Fixed both critic findings from the earlier attempt: the not-shipped-to-voice test now first asserts `mcp_only_tools()` contains `search_spotify` (fails to compile on a reverted tree); added the `speech-understanding` spec delta (MODIFIES 'Tool schema is the single source of truth', full requirement copied) and listed it in proposal.md; tasks.md 1.4 covers archive-time diff and promote of the two linked tests.
- Tests added (tests/mcp_tool_surface_search_spotify.rs): `search_spotify_returns_every_rungs_shortlist_and_never_touches_the_player`, `search_spotify_with_empty_query_is_a_validation_error_with_no_api_call`, `search_spotify_when_unauthorised_returns_a_typed_error`, `search_spotify_is_not_shipped_to_the_voice_model`.
- Mutation: 4 mutations inside the diff, all red. Gate: `make test-local` EXIT=0.
- Outstanding: archive-time promote of the linked tests; human Pi deploy and replay of the 37 November queries into `probe-2026-11-29/`.
