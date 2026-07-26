# Stage 4: resolve by description, not just by name

Status: needs-triage — **re-framed 2026-07-26.** This was "latest album"; it is
now the general capability that contains it. Rationale (mazda): hardcoding
"latest" as an album special-case is the wrong shape — the real want is much
better resolution when there is no exact name match, e.g. *"the Doors album with
Riders on the Storm on it"*.
Reported: 2026-07-26
Reporter: mazda (reported as a real failure); confirmed and re-scoped by code review

## What

Today the Spotify intent surface is a set of **flat name fields** —
`track|album|artist|playlist|show|episode|genre|year|query`
(`radiobox-common/src/skill_prompts.rs:598-693`). Every one of them assumes the
user *names* the thing they want.

People frequently don't. They describe it:

| Utterance | How it's described | Axis |
|---|---|---|
| "the Doors album with Riders on the Storm on it" | by what it contains | relational |
| "Charli XCX's latest album" | by recency | relational |
| "my Release Radar" | by whose it is | personal |
| "my liked songs" | by whose it is | personal |
| "the one with the pyramid on the cover" | by world knowledge | knowledge |
| "that song from the film with the dream heist" | by association | knowledge |

None of these is a name, and the schema has nowhere to put them. So the words get
dropped as filler or baked into a name field where they poison the API filter
(`album:"latest…"`), and the cascade then plays `albums.first()` — Spotify's
*popularity* order (`search.rs:253-262`). **You reliably get the artist's
best-known album rather than the one you described. No error, no confirmation,
just the wrong record.**

## The key finding: the general case is cheaper than the special case

`RawTrack` deserialises only `uri`, `name`, `popularity` (`search.rs:28-35`). But
Spotify's track objects in a search response carry a full **`album`** object and
an **`artists`** array. Both are discarded at the deserialisation boundary.

So *"the Doors album with Riders on the Storm on it"* is:

1. `type=track`, `q=track:"riders on the storm" artist:"the doors"`
2. take the top track
3. read `track.album.uri`
4. play it

**One existing API call, no LLM, no external metadata source** — blocked only by
three missing lines in a struct. This is the same root cause as
[[04-spotify-match-confidence]]: the response model is lossy, and that one
decision is upstream of several apparently-unrelated gaps.

## Three tiers, simplest first

This mirrors the house rule already in `CLAUDE.md` — *"content access prefers the
simplest tier that works (RSS > API > browser)"* — applied to **metadata
resolution** instead of content resolution.

### Tier 1 — relational, deterministic (no LLM, no new dependency)

Resolve one entity from another using data Spotify already returns:

- **containment**: track → its album (the Doors case). Needs `album` on `RawTrack`.
- **attribution**: track/album → its artist. Needs `artists` on `RawTrack`/`RawAlbum`.
- **recency**: artist → newest album. Needs `/v1/artists/{id}/albums` — the one
  genuinely new endpoint (see Tier 2 for why the sort is the hard part).

Prior art to copy: `expand_show_to_latest_episode` (`skills/spotify/episodes.rs:31-66`)
— pass-through when the pick isn't the right kind, **fail-open on every error
path** so playback still starts from the original pick. Wired at `play.rs:118`
between search and device lookup. An `expand_*` for each relation slots into the
same seam with the same discipline.

### Tier 1b — personal scope ("my …") — MUST NOT REGRESS

**"play my Release Radar" has to keep working**, along with "my Discover Weekly",
"my liked songs", "my playlists".

Current state, worth verifying against a real turn before touching anything: the
client surface has **no library endpoints at all** — it calls `/v1/search`,
`/v1/me/player/*` and `/v1/shows/{id}/episodes`, and nothing else. The playlist
path takes the first search result whose `owner.id == "spotify"`, else
`playlists.first()` (`search.rs:306-325`). Release Radar *is* Spotify-owned, so
that heuristic probably surfaces something plausible — but it is resolving via
**public search, not the user's library**, so it may be finding a different
user's playlist of the same name rather than the personalised one.

What this actually needs: `/v1/me/playlists` (and `/v1/me/tracks`,
`/v1/me/albums` for the others), plus a `mine: true` / possessive concept in the
intent surface so "my X" is distinguishable from "X".

**Collision warning.** Recency-flavoured phrasings mean very different things and
must stay distinct: *"play the new Charli XCX"* (artist discography) vs *"play my
Release Radar"* (personal playlist of new releases) vs *"play some new music"*
(editorial/new-releases). A flat `latest: bool` flag would smear these together —
which is precisely why the original "hardcode latest" shape was rejected.

### Tier 2 — metadata graph (MusicBrainz)

Use where Spotify's model is genuinely wrong for the question, not as a general
replacement. Spotify's catalog is **edition-level**: deluxe editions, remasters
and anniversary pressings all carry newer `release_date`s than the original, so
sorting a discography by date hands you "Brat (Deluxe)" or a 2024 remaster of a
1994 record. That was flagged as the hardest open question in this slice.

MusicBrainz models exactly this distinction:

- a **release group** is the abstract album; individual **releases** are editions
- the release group carries a **first-release-date** — literally the "when did
  this album actually come out" answer Spotify makes hard
- it also has real **artist disambiguation** (many artists share a name), which
  helps the artist-resolution step

Flow: resolve artist in MusicBrainz → release groups sorted by first-release-date
→ the actual latest album *title* → search Spotify for that exact title + artist
to get a playable URI. **That second hop is a much easier search** (exact title,
exact artist), so match confidence on this path is near-trivial.

Practicalities: MusicBrainz is millions of artists, so this is API-on-demand, not
a startup fetch like `podcasts.json`. Anonymous use is rate-limited (~1 req/sec)
and requires a meaningful User-Agent — check current policy before building.
Household volume is well inside that. Caching hot artists is the obvious
optimisation; a local dump/mirror is a much heavier option to hold in reserve.

### Tier 3 — world knowledge (hosted model)

For descriptions no metadata query can answer: cover art, film/TV association,
"the one that goes…". This is the one place in the whole programme where **more
thinking power is genuinely the answer** — and it is a good fit: rare,
latency-tolerant (the user asked a complex question and expects a pause),
reasoning-shaped, and it fails gracefully by falling back to today's search.

Resolve to a *name*, then hand that name to Tier 1. Never let a model emit a URI
directly — hallucinated identifiers would play arbitrary content.

See [[01-verify-ranker-live-in-prod]] for the standing caveats on adding a hosted
model: it would be this repo's **first external dependency** (verified — nothing
in `crates/`, `resolver/src/` or `satellite/` talks to any cloud API today), and
it changes the privacy posture of a household voice device.

## What this means for the intent surface

Not a `latest: bool`. The schema needs to express **what kind of thing is wanted
and how to find it** — a selector/relation alongside the name fields, e.g.
*target = album, via = contains(track), scope = mine|any, order = newest*.

This settles the old "recency field vs separate tool" question in a better
direction than either option: it isn't a recency feature at all, so it shouldn't
be a recency flag. It is one schema concept that covers recency, containment and
personal scope together, and leaves room for Tier 3.

**Either way**, one prompt change is still needed: the scoped prompt strips
recency filler but teaches it only for `show` (`spotify/intent.rs:40`). That
instruction must become field-aware, or music keeps losing the word before it can
be used.

## Open questions

1. **How far into Tier 1 for a first cut?** Containment (the Doors case) is
   nearly free once the response model is fixed. Recency needs a new endpoint and
   the Tier 2 dedup story. Suggested split: containment + attribution first,
   recency second.
2. **Reissue policy**, if Tier 2 is deferred: dedup by normalised album name and
   keep the earliest date per name, then take the newest of those. Sanity-check
   against Charli XCX and Taylor Swift (Taylor's Versions) — both adversarial.
3. **Does "my X" need its own slice?** It may be cleaner as a separate issue —
   it's the only axis needing new *auth-scoped* endpoints, and it carries a
   regression risk the others don't.

## Test surface

- **Regression first**: "play my Release Radar" must behave no worse than today.
  Capture current behaviour before changing anything.
- Containment: "the Doors album with Riders on the Storm on it" → `L.A. Woman`'s
  album URI, via one track search.
- Extraction: "play Charli XCX's latest album" → `artist='charli xcx'` + a recency
  selector, **not** `album='latest'`. Add to corpus replay, checked per-quant
  against prod nvfp4.
- Deserialisation: a `RawTrack` payload lacking `album`/`artists` still parses.
- Fail-open: every error path still plays the pre-expansion pick.
- Regression: plain "play Charli XCX" and "play brat by Charli XCX" unchanged.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/search.rs:28-52` — `RawTrack`/`RawAlbum` (the lossy structs)
- `crates/radiobox-orchestrator/src/spotify/search.rs:306-325` — the playlist path ("my X" today)
- `crates/radiobox-common/src/skill_prompts.rs:598-693` — `play_spotify_schema`
- `crates/radiobox-orchestrator/src/skills/spotify/intent.rs:22-53` — scoped prompt
- `crates/radiobox-orchestrator/src/spotify/types.rs:97-117` — `StructuredQuery`
- `crates/radiobox-orchestrator/src/skills/spotify/episodes.rs:31-66` — fail-open expansion pattern
- `crates/radiobox-orchestrator/src/skills/spotify/play.rs:118` — the wiring seam
- `crates/radiobox-orchestrator/src/spotify/episode_date.rs` — reusable variable-precision date parsing

## Related

- [[04-spotify-match-confidence]] — **same root cause** (lossy response model);
  fix the deserialisation once and both slices benefit
- [[01-verify-ranker-live-in-prod]] — hosted-model caveats for Tier 3
- [[08-spotify-query-extraction-misfires]] — same extraction surface
