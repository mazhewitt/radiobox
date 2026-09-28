# Spotify plays the wrong thing for artist names that sound right but are spelled differently

Status: ready-for-human (2026-09-28 — deployed 09-27; change `spotify-soundalike-artist-match` archived 2026-09-28 with task 2.2 carried here: no sound-alike query has been spoken yet (10 `spotify search attempt` lines 09-24→28, all exact names). Close when the first "love cat"/"wren"-style attempt appears — check whether Luvcat/Ren are in Spotify's top 5 and whether an obscure exact match beat a popular sound-alike) — was: code landed 2026-09-24; real-response check (do Luvcat/Ren appear in Spotify's top 5?) owed via the Pi `spotify search attempt` picked_* logs after deploy (openspec change spotify-soundalike-artist-match task 2.2), then archive the change — was: ready-for-agent (decided 2026-09-23, Maz — play a phonetic artist match and say its name; no confirm; strict exact-wins first) — was: needs-triage (one decision blocks `ready-for-agent`: confirm or play on a sound-alike hit, see "Decision needed")
Reported: 2026-09-23
Reporter: mazda (symptom, confirmed "luvcat") / Claude (diagnosis)
Parent: `04-spotify-side.md` §A. This is a narrow, offline-testable slice of it that
does **not** wait on Gate 1.

## Incident (2026-09-23 evening, Pi)

Two artists took five voice turns and a phone to get right. What played comes from
`radiobox-librespot` `Loading <…>` lines. The orchestrator doesn't log it (see
part 2).

| Time | Said (transcript) | Search | Played | Wanted |
|---|---|---|---|---|
| 19:35:04 | "play love cat on spotify" | `q="love cat" types=artist,album,playlist hit=true` | "Call Out My Name", then "Catch Catch" | **Luvcat** |
| 19:35:33 | "play the artist called love cat" | same | nothing new loaded | Luvcat. mazda gave up and played "He's My Man" (Luvcat) from the phone at 19:37 |
| 19:59:14 | "play wren on spotify" | `q="wren" … hit=true` | a *track* called "Wren" | **Ren** |
| 20:00:03 | "…play wren on spotify" | same | nothing new loaded | Ren |
| 20:00:21 | "play the artist called wren on spotify" | same | nothing new loaded | Ren |
| 20:00:46 | "play the artist called ren, r-e-n" | `q="ren"` | "Hi Ren" ✅ | Ren |

Ezra Collective at 19:42 worked first time. That name is spelled the way it sounds.

## Why

A voice interface has no spelling. ASR guesses one ("love cat", "wren"), and the
artist-only path in `resolve_outcome` (`crates/radiobox-orchestrator/src/spotify/search.rs`,
step 6, about line 381) accepts the top artist only on an **exact** match after
`normalise_for_match`:

```rust
if normalise_for_match(&top.name) == normalised_q { … ContextKind::Artist … }
```

"lovecat" ≠ "luvcat", so the path falls through to "Spotify-owned playlist → top
album → any playlist", and whatever matches the literal string plays silently.
For "wren" there may well be a real (obscure) artist or album named Wren that wins
exactly. In both cases the most likely intended artist, a popular sound-alike, is
never considered. Only `artists.first()` is looked at, although `limit=5` is
fetched. The comment at `search.rs:420` says we "fall through to the LLM rerank
than guess", but no rerank exists on the Spotify path (`types.rs:204` says so).

The shape matches that of the BBC mishearings that the resolver already handles with
Double Metaphone (`resolver/src/resolver/candidatePick.ts`, `double-metaphone`
in `resolver/package.json`):

- love cat / luvcat → both `LFKT`
- wren / ren → both `RN`

## Proposal

**Part 1: sound-alike artist match (the fix).** In the artist-only branch:

1. Keep the exact match first, but check **all** returned artists, not just
   `.first()`.
2. If there's no exact hit, compute a phonetic key (Double Metaphone; `rphonetic`
   is one Rust option, or port the resolver's normalisation) for the query and for
   each returned artist. Collect the artists whose key equals the query's key.
3. Pick the most popular of those (`RawArtist.popularity` is already
   deserialised and currently `dead_code`). That ordering is fine here because
   every candidate is in the same "phonetic" band (the band rule in the README
   decisions table).
4. Mark the outcome as a phonetic pick (`SearchOutcome` needs a variant or flag)
   so the caller can apply the decision below.

Open sub-question: exact-but-obscure vs phonetic-but-popular. "wren" may match an
artist literally called Wren with popularity near zero, while Ren is far more
popular. For voice, the spelling is ASR's guess, not the user's, so there's a case
for a popularity gap that lets the sound-alike beat a weak exact match. That's a
threshold, so it's a data question. Start with the strict version (exact wins),
which fixes Luvcat; revisit Ren once part 2 gives us logs.

Caveat: we don't yet know what Spotify's artist search actually returns for
"love cat" and "wren". Spotify's own fuzzy search may or may not put Luvcat or Ren
in the top 5. The first test fixture should be captured from a real response (from
the dev VM's Spotify session, **not** by replaying the Pi's refresh token; see
memory `spotify-token-revocation-rootcause`). If Spotify doesn't return them, the
fix needs a second query (for example `type=artist` with the phonetic spelling
variants), and this plan changes.

**Part 2: log what was picked (do this regardless; one line).** Today
`spotify search attempt` logs `hit=true` and nothing else, so what actually played
had to be reconstructed from librespot. Add the picked `name`, `kind` and `uri`,
plus the top artist name when the artist path didn't take it, to that log line (or
a span attr). That also provides the data for §A's Gate 1.

## Decision needed (blocks ready-for-agent)

README decision **D2** (BBC): "A sound-alike never plays without a human saying
yes". Does it carry over to music?

- **Confirm** ("Did you mean Luvcat?"), reusing the shipped confirm flow. This is
  consistent with D2 and safe, but costs a turn.
- **Play**, then say the name ("Playing Luvcat"), so a wrong guess costs one
  "stop". Music is lower-stakes than a programme, and the current behaviour
  already plays a wrong guess silently, so this is strictly better than today
  even without confirmation.

## Test surface

`resolve_outcome` is pure over a parsed `SearchResponse` plus `StructuredQuery`.
There are existing wiremock tests in `search.rs` (`search_artist_only_uses_bare_query`
and others). Red cases:

- artists `[Lovecats (pop 20), Luvcat (pop 60)]` with `q.artist="love cat"`: today
  the pick is a playlist or album; wanted is Luvcat with the phonetic flag.
- An exact match beats a phonetic one when both are present, under the strict
  version.
- No phonetic match: unchanged fallback (no regression to the Release Radar
  characterisation test).

## Where it lives

- `crates/radiobox-orchestrator/src/spotify/search.rs:244-418`: `resolve_outcome`, step 6
- `crates/radiobox-orchestrator/src/spotify/search.rs:71-77`: `RawArtist` (popularity unread)
- `crates/radiobox-orchestrator/src/spotify/types.rs`: `SearchOutcome`
- `resolver/src/resolver/candidatePick.ts`: the BBC phonetic precedent and `PHONETIC_SCORE_CAP`

## Comments


- 2026-09-23 (Maz, via Claude, batch triage): **decision: play, then say the name.** BBC's D2 ("a sound-alike never plays without a yes") does **not** carry over to music. A phonetic artist pick plays immediately and the ack names the artist ("Playing Luvcat"), so a wrong guess costs one "stop".
  - Keep it strict for now: an exact match wins over a phonetic one. The Ren-vs-obscure-Wren popularity threshold waits for part 2's logs.
  - Part 2 (log picked `name`/`kind`/`uri` plus top artist) is in scope for the same change.
  - The caveat still applies: capture the first fixture from a real Spotify response on the dev VM. If Luvcat/Ren aren't in the top 5, stop and escalate, because the plan changes (second query).

- 2026-09-24 (scratch-loop, opus-implementer + adversarial-critic, one retry + resolution check): **landed as OpenSpec change `openspec/changes/spotify-soundalike-artist-match/`** (MODIFIED spotify-playback "Voice-initiated Spotify track, album, artist, and playlist playback", full copy; `--strict` valid; the no-fields legacy scenario is byte-identical to main).
  - `crates/radiobox-orchestrator/src/spotify/search.rs` step 6: an exact `normalise_for_match` hit on ANY returned artist wins, as a plain pick with no speech. Otherwise, **for artist-only requests (`q.artist` set, never a freeform `query`)**, the artist with the highest `popularity` whose Double Metaphone code matches is picked (`rphonetic` 4, codes uncapped in length; codes shorter than 2 are ignored on both sides, so RN is kept and A/M/T are not). Ties, and missing popularity, go to the earlier Spotify rank. This returns `SearchOutcome::PhoneticArtist`, and `skills/spotify/play.rs` speaks "Playing <artist>" only for it. The `spotify search attempt` log gains `picked_name`/`picked_kind`/`picked_uri`/`phonetic`, plus `top_artist` when the artist path didn't take the pick.
  - Critic round 1 found 3 majors. (1) The phonetic step also ran on freeform queries: "jazz" [JS,AS] matched the artist "Yes" [AS] and would have replaced the jazz playlist. It is now gated on `q.artist`. (2) `max_by_key` tie-break picked the LAST equal-popularity match; now the earlier rank wins. (3) The real-fixture gate was skipped; see below. Minors: the short-code minimum, `top_artist` wiring test, Wren/Ren order, and a no-op `default-features`. The resolution check confirmed all fixed.
  - **Fixtures are SYNTHETIC. This deviates from the decision's "capture the first fixture from a real Spotify response".** No safe unattended capture path exists: the dev VM runs `spotify-dev-mock`, and minting a real token needs an interactive `make spotify-auth` login (a known landmine for the Pi's session, memory `spotify-token-revocation-rootcause`). Shipping is still safe: if Spotify doesn't return Luvcat/Ren in the top 5, no phonetic candidate exists and today's fallback runs unchanged. The new picked_*/top_artist log fields on the Pi answer the question. If Luvcat/Ren turn out to be absent, the "second query" redesign from the Proposal applies.
  - Tests: `spotify/search_soundalike_tests.rs` (a child module, keeping `search.rs` under its size baseline) and `skills/spotify_search_fallback_tests.rs`. The implementer ran 10 mutations in round 1 plus the tie-break/min-length/artist-gate mutations in round 2, all red. `make test-local` EXIT=0 on a clean single run by the main loop: the implementer's own round-2 gate ran twice at once into one log and was killed.

