# The Spotify side: one lossy struct under three symptoms

Status: ready-for-human — **consolidated 2026-07-29** from the three files that
were `04-spotify-match-confidence`, `06-resolve-by-description` and
`08-spotify-query-extraction-misfires` (originals preserved verbatim in
`archive/`). They are merged because they are not three problems: they share one
root cause and two gates, and working them separately means paying for the same
evidence pull and the same struct change three times.
Reported: 2026-05-15 (C), 2026-07-26 (A and B)
Reporter: mazda (C, and the real failure behind B); claude (architecture review)

## The one-paragraph version

`RawTrack` deserialises `uri`, `name`, `popularity` and nothing else
(`search.rs:28-35`), while Spotify's track objects in the very same response
carry a full `album` object and an `artists` array. Those fields are dropped at
the deserialisation boundary, and that single decision is upstream of **all
three** symptoms below: no artist name to compare against means no match
confidence (A); no album on the track means no containment queries (B); and
`popularity` is deserialised, marked `#[allow(dead_code)]`, and never read.
**Fix the response model once and three slices unblock.** It is the cheapest
high-leverage change in the programme.

## The two shared gates

Nothing here should start before these, and both are human/prod tasks — which is
why the whole file is `ready-for-human` and out of scope for the agent loop.

**Gate 1 — one activations pull.** A sample of real Spotify turns off the active
host, tabulated two ways: `(transcript, extracted_query)` settles C, and
`(extracted_query, served_result)` settles A's thresholds. **Pull once, resolve
both.** ~100+ turns, or a week. Without it, A's strictness question is a guess
dressed as a decision, and this slice will start refusing or confirming music
that currently plays.

**Gate 2 — the response model.** ~~Add `artists` to `RawTrack`/`RawAlbum` (name
only) and `album` to `RawTrack`.~~ **Split out 2026-08-02 to
[[13-spotify-response-model]] and marked `ready-for-agent`** (mazda: "split out
the loopable elements"). It changes no behaviour on its own, so the "arguably
this could go to the loop ahead of Gate 1" note below was taken up. The
characterisation test for *"play my Release Radar"* (§B's regression risk) went
with it, as sub-item 2 — also pure characterisation, also offline.

Mechanical, offline-testable, and it is the enabling step for A and B both.
Arguably this one *could* go to the loop ahead of Gate 1, since it changes no
behaviour on its own.

Suggested order: Gate 2 (free, inert) → Gate 1 (unblocks the judgement calls) →
A → B tier 1 → C.

**What keeps this file `ready-for-human`:** Gate 1 alone. A's thresholds, B's
tier-1 scope and C's whole premise all need the activations sample; none of
them is a design question anyone can settle from the code.

---

## A. Spotify cannot tell a good match from a bad one

*(was `04-spotify-match-confidence`; the original carries the full code-reference
list and test surface)*

`SearchOutcome` is two variants — `Pick(SearchResult) | Empty`
(`spotify/types.rs:209-215`). The cascade (`search.rs:218-374`) takes `.first()`
of the dominant type and plays it. The only "confidence" is *existence*: did
Spotify return ≥1 item. Since `type=track` returns *something* for almost any
string, **a misheard title plays a wrong track silently**, and there is no
refusal path short of zero results.

The shortlist is already bought and thrown away: `search.rs:154-158` requests
`limit=5` and the cascade takes `.first()` — **four candidates per query
discarded**, the exact data a "did you mean" needs.

This is the asymmetry that makes the same request feel differently-broken
depending on which provider it lands on, and it is why the shipped verdict layer
covers BBC only: BBC can already say how sure it is, and Spotify structurally
cannot.

**Approach.** Reuse the BBC scorer, do not invent a second one — the resolver's
`scoreTitle` (`candidatePick.ts:45-54`) is symmetric, single-token-capped and
provider-neutral; port it to Rust or expose it as an endpoint. Score the
*returned item against the spoken fields* (title vs `track`/`album`, artist vs
`artist`), combine conservatively, and emit a verdict rather than a bool.

**Settled.** Thresholds use the shared `Thresholds` struct with separate values
(so bands mean the same thing everywhere, tuned independently). `popularity`
breaks ties **within a band only** — never lifting a candidate into a higher one,
or the verdict quietly becomes a popularity prior.

**Open, data-gated.** *How strict?* Music has a far wider legitimate gap between
spoken and catalogued titles than BBC programmes do — featured artists, remaster
suffixes, "(Deluxe)", live versions — so the BBC thresholds almost certainly do
**not** transfer. Pick the numbers from Gate 1.

## B. Resolve by description, not just by name

*(was `06-resolve-by-description`; the original carries the full three-tier
design, the MusicBrainz reasoning and the test surface)*

The intent surface is flat name fields —
`track|album|artist|playlist|show|episode|genre|year|query`
(`skill_prompts.rs:598-693`). Every one assumes the user *names* the thing.
People describe it instead: *"the Doors album with Riders on the Storm on it"*
(containment), *"Charli XCX's latest"* (recency), *"my Release Radar"*
(personal), *"the one with the pyramid on the cover"* (world knowledge). The
words get dropped as filler or baked into a name field where they poison the API
filter (`album:"latest…"`), and the cascade plays `albums.first()` in Spotify's
*popularity* order. **You reliably get the artist's best-known album rather than
the one you described — no error, no confirmation, just the wrong record.**

The key finding is that the general case is *cheaper* than the special case. Once
Gate 2 lands, the Doors case is: `type=track` search → top track →
`track.album.uri` → play. **One existing API call, no LLM, no new dependency.**

Three tiers, simplest first, mirroring the house rule (*RSS > API > browser*)
applied to metadata: **Tier 1** relational/deterministic (containment,
attribution, recency) using the fail-open `expand_show_to_latest_episode` pattern
at the `play.rs:118` seam; **Tier 2** MusicBrainz, only where Spotify's
edition-level catalog is genuinely wrong — release *groups* carry a
first-release-date, which is the "when did this album actually come out" answer
that deluxe/remaster editions destroy; **Tier 3** a hosted model for descriptions
no metadata query can answer, resolving to a *name* handed back to Tier 1, never
to a URI.

**Must not regress: "play my Release Radar".** The client has no library
endpoints at all — the playlist path takes the first search result whose
`owner.id == "spotify"` (`search.rs:306-325`). Release Radar *is* Spotify-owned
so this probably surfaces something plausible, but it resolves via **public
search, not the user's library**, so it may be finding a different user's
playlist of the same name. Capture current behaviour before touching anything.

**Collision warning.** *"the new Charli XCX"* (discography) vs *"my Release
Radar"* (personal playlist of new releases) vs *"some new music"* (editorial) must
stay distinct. A flat `latest: bool` smears them together — which is exactly why
the original "hardcode latest" framing was rejected. The schema needs *target /
via / scope / order*, not a recency flag.

**Open.** How far into Tier 1 for a first cut (suggest containment + attribution
first, recency second); the reissue-dedup policy if Tier 2 is deferred
(adversarial cases: Charli XCX, Taylor's Versions); and whether "my X" wants its
own slice, since it is the only axis needing auth-scoped endpoints and carries a
regression risk the others don't.

## C. Scoped-LLM query extraction may misfire on awkward phrasings

*(was `08-spotify-query-extraction-misfires`, parked as 13.1 at the close of
`add-spotify-playback`)*

`SpotifySkill::dispatch` has a fast-path regex (`SPOTIFY_CLAIM_RE`, <1 ms, covers
~all canonical "play X on spotify") and a scoped-LLM fallback for everything
else. The scoped prompt was tuned blind during the S4 ship. There is **no
observed regression** — and no positive evidence the extracted queries are clean
either.

Signals to look for in the Gate 1 sample: query retains stop words ("could",
"please") → prompt didn't strip filler; query swallows the imperative → same;
query *shorter* than intent ("blur" for "blur the band") → fine, that's the
point. Search succeeded on the **wrong entity** is **not this issue** — that's A,
downstream of extraction.

If a pattern emerges: widen the fast-path regex (preferred — bypasses the LLM
entirely) or add a few-shot anchor to the scoped prompt. Land a fixture in
`level4_e2e.rs` for any phrasing that misfired.

B also touches this surface: the scoped prompt strips recency filler but teaches
it only for `show` (`intent.rs:40`). That instruction must become field-aware, or
music keeps losing the word before it can be used.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/search.rs:28-52` — `RawTrack`/`RawAlbum`/`RawShow`, **the lossy structs**
- `crates/radiobox-orchestrator/src/spotify/search.rs:154-158` — `limit=5`, four discarded
- `crates/radiobox-orchestrator/src/spotify/search.rs:218-374` — `resolve_outcome` cascade
- `crates/radiobox-orchestrator/src/spotify/search.rs:306-325` — the playlist path ("my X" today)
- `crates/radiobox-orchestrator/src/spotify/types.rs:189-215` — documented heuristic + `SearchOutcome`
- `crates/radiobox-orchestrator/src/ranking.rs:38-66` — the BBC `Thresholds` to mirror
- `crates/radiobox-orchestrator/src/skills/spotify/intent.rs:22-53,77-111` — scoped prompt, claim regex
- `crates/radiobox-orchestrator/src/skills/spotify/episodes.rs:31-66` — the fail-open expansion pattern to copy
- `crates/radiobox-orchestrator/src/skills/spotify/play.rs:118` — the wiring seam
- `crates/radiobox-common/src/skill_prompts.rs:598-693` — `play_spotify_schema`
- `crates/radiobox-orchestrator/src/activations.rs` — where `intent.args` lands
- `resolver/src/resolver/candidatePick.ts:45-54` — the scorer to reuse

## Related

- `archive/05-resolution-verdict-and-confirm.md` — shipped for BBC; consumes A,
  and cannot cover music until A exists
- `archive/01-verify-ranker-live-in-prod.md` — standing caveats on a hosted
  model, which Tier 3 would make this repo's first external dependency
- `archive/04-…`, `archive/06-…`, `archive/08-…` — the originals, unedited

## 2026-11-29: Gate 1 pulled; where the work went

The activations pull this file asks for was done on the Pi's logs for 2026-11-01 to
2026-11-29 (32 turns that reached Spotify, 24 Spotify-intended requests). Findings and
next steps are in three tickets, so this file is now background:

- §A (no match confidence) and §C (extraction misfires): `20-kev-verdict-over-the-spotify-shortlist.md`,
  which waits on `19-log-the-spotify-shortlist.md`. §C's "no observed regression" no
  longer holds: six turns played the wrong thing because the request was filed under
  the wrong kind.
- The largest failure was not inside Spotify at all: 10 of 24 requests went to the BBC
  because no provider was named. `18-song-by-artist-with-no-provider-plays-a-bbc-programme.md`.
- §B (resolve by description) did not occur in the month. Leave it.
- §C mentions a "fast-path regex" for extraction. There is none: the regex only claims
  the turn; Gemma always extracts.

