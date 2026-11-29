# Log what Spotify search returned, not only what was picked

Status: ready-for-agent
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
