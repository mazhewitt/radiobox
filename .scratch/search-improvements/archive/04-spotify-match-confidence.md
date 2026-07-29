# Stage 3: Spotify cannot tell a good match from a bad one

Status: ready-for-human — two of the three open questions were settled 2026-07-26
(thresholds use the shared type with separate values; popularity breaks ties
within a band only). The one that remains — **how strict** — is deliberately
data-gated: it needs the activations sample, not a judgement call, because this
slice will start refusing or confirming music that currently plays. Hard
prerequisite for [[05-resolution-verdict-and-confirm]] covering Spotify at all.
Reported: 2026-07-26
Reporter: claude (architecture review of the whole search surface)

## What

The Spotify path has **no concept of match quality**. `SearchOutcome` is a
two-variant enum — `Pick(SearchResult) | Empty` (`spotify/types.rs:209-215`) —
carrying `{uri, name, kind}`. The resolution cascade (`search.rs:218-374`) picks
`.first()` of the dominant type and plays it. The only "confidence" is
*existence*: did Spotify return ≥1 item.

Concretely, the code never compares what you said against what came back:

- Steps 1–5 of the cascade (track / album / show / genre / playlist — i.e. every
  structured path) never touch `q.artist` or `q.track` when checking the result.
  `if has_value(&q.track) { if let Some(t) = tracks.first() { return Pick(t) } }`.
- `RawTrack` / `RawAlbum` (`search.rs:28-52`) **don't even deserialise an
  `artists` field**, so the returned artist name isn't available to compare.
  `RawShow` is `uri` + `name` only.
- `popularity` *is* deserialised on `RawTrack`/`RawArtist`/`RawAlbum` and marked
  `#[allow(dead_code)]` — never read.
- The one text comparison that exists (`normalise_for_match`, `search.rs:336-347`)
  is exact-after-normalisation and used only as a *type selector* on the
  artist-only path — not as a plausibility gate. Its own doc comment claims a
  miss means "we'd rather fall through to the LLM rerank than guess", but **there
  is no LLM rerank** (removed per `types.rs:206`); falling through plays
  `albums.first()` / `playlists.first()` anyway.
- No fuzzy-matching code exists anywhere in the orchestrator: a grep for
  `levenshtein|jaro|fuzzy|strsim|similarity` hits only `wake_phrase.rs`.
- `ranking.rs` (the BBC thresholds) is **never imported** by anything under
  `src/spotify/` or `src/skills/spotify/`.

Since Spotify's `type=track` search returns *something* for almost any string, a
misheard title plays a wrong track silently. There is no refusal path short of
zero results.

## Why it matters beyond Spotify

This is the asymmetry that makes the same request feel differently-broken
depending on which provider it lands on, and it's why
[[05-resolution-verdict-and-confirm]] can't simply be applied to both: BBC can
already *say* how sure it is, and Spotify structurally cannot. This slice gives
Spotify the vocabulary.

Note the shortlist is already being fetched and thrown away: `search.rs:154-158`
requests `limit=5` and the cascade takes `.first()`. **Four candidates per query
are discarded** — the same data a "did you mean" needs, already paid for.

## Approach

1. **Deserialise what's needed to compare.** Add `artists` to `RawTrack` and
   `RawAlbum` (name only), and `album` to `RawTrack`. This is the enabling step,
   it's independently useful for spoken confirmations ("Brat by Charli XCX?"),
   and it is **the shared root cause with [[06-resolve-by-description]]** —
   `track.album` is exactly what makes "the Doors album with Riders on the Storm
   on it" a one-call deterministic lookup. Fix the response model once; two
   stages benefit.
2. **Reuse the BBC scorer, don't invent a second one.** The resolver's
   `scoreTitle` is a symmetric token-coverage score with a single-token cap
   (`candidatePick.ts:45-54`) and it is provider-neutral. Either port it to Rust
   for reuse, or expose it as a small resolver endpoint. **Do not** write a
   second, subtly-different scorer — one scorer is the whole point of the
   `2026-07-12-unify-candidate-scoring` change.
3. **Score the returned item against the spoken fields**, not against the query
   blob: title vs `track`/`album`, artist vs `artist`. Combine conservatively
   (min, matching the existing scorer's spirit).
4. **Emit a verdict**, not a bool — feeding [[05-resolution-verdict-and-confirm]].
   Keep the shortlist rather than discarding indices 1–4.

## Open questions

1. **How strict?** — **still open, and deliberately data-gated.** This slice will
   start refusing / confirming things that currently play. Music has a much wider
   legitimate gap between spoken and catalogued titles than BBC programmes do
   (featured artists, remaster suffixes, "(Deluxe)", live versions), so the BBC
   thresholds almost certainly do **not** transfer as-is. Pick the numbers from
   the activations sample, not from first principles.
2. **Where do the thresholds live?** — **settled by default: shared type,
   separate values.** Reuse the env-overridable `Thresholds` struct so the bands
   mean the same thing everywhere, but tune Spotify's numbers independently of
   BBC's. Say so if you'd rather have one shared set.
3. **Does `popularity` earn its keep as a tie-break?** — **settled 2026-07-26:
   yes, but only within a band.** Text match decides which confidence band a
   candidate lands in; `popularity` may only reorder candidates *inside* one. It
   must never lift a candidate into a higher band — otherwise the verdict stops
   meaning "how well does this match what they said" and quietly becomes a
   popularity prior. Handles the real case of several equally-good text matches
   ("play yesterday" → the Beatles, not an obscure cover), and the field is
   already deserialised and unused (`#[allow(dead_code)]`), so it's free.

   Correction to an earlier draft of this issue: popularity does **not** meaningfully
   conflict with [[06-resolve-by-description]]. That slice resolves the artist
   and then lists their discography by release date, bypassing search relevance
   entirely — the two barely interact.

## Suggested first step

Pull a sample of real Spotify turns from the activations buffer (`intent.args`
records the extracted structured fields) and tabulate spoken-vs-served. That is
the same evidence the BBC side has in the programme README table, and it's what
turns question 1 from a guess into a measurement. It also settles
[[08-spotify-query-extraction-misfires]], which is blocked on exactly the same
sample — **pull once, resolve both.**

## Test surface

- Unit tests over the new scorer wiring: exact match → high; plausible variant
  ("brat" vs "BRAT (deluxe)") → mid band; unrelated → low.
- A regression fixture for each real misfire the activations sample turns up.
- Deserialisation test: a `RawTrack` payload without `artists` still parses.

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/search.rs:28-52` — `RawTrack`/`RawAlbum`/`RawShow`
- `crates/radiobox-orchestrator/src/spotify/search.rs:218-374` — `resolve_outcome` cascade
- `crates/radiobox-orchestrator/src/spotify/search.rs:154-158` — `limit=5`
- `crates/radiobox-orchestrator/src/spotify/search.rs:376-388` — `normalise_for_match`
- `crates/radiobox-orchestrator/src/spotify/types.rs:189-215` — the documented heuristic + `SearchOutcome`
- `crates/radiobox-orchestrator/src/ranking.rs:38-66` — the BBC `Thresholds` to mirror
- `resolver/src/resolver/candidatePick.ts:45-54` — the scorer to reuse

## Related

- [[05-resolution-verdict-and-confirm]] — consumes this; can't cover music without it
- [[08-spotify-query-extraction-misfires]] — same activations sample settles both
- [[06-resolve-by-description]] — **same root cause** (lossy response model); also
  interacts via the `popularity` question
