## 1. Implementation

- [x] 1.1 Failing `resolve_outcome` tests: sound-alike picked by popularity and flagged; non-first exact match wins; exact beats a more popular sound-alike; strict Wren beats Ren; no match keeps the fallback
- [x] 1.2 Failing `dispatch_play_spotify` tests: a sound-alike pick speaks "Playing Luvcat"; an exact pick stays silent
- [x] 1.3 Failing log tests: the attempt line carries picked name/kind/uri, `phonetic`, and `top_artist` only when the artist path did not take the pick
- [x] 1.4 Implement: all-artists exact match, artist-only Double Metaphone sound-alike (`rphonetic`, uncapped code length, min code length 2, earlier-rank tie-break), `SearchOutcome::PhoneticArtist`, ack in `play.rs`, log fields

## 2. Verification

- [ ] 2.1 `make test-local`
- [ ] 2.2 After a Pi deploy, check the `spotify search attempt` lines for "love cat" / "wren" style queries: whether Luvcat/Ren appear in Spotify's top 5 (if not, the plan needs a second artist query), and how often an obscure exact match beats a popular sound-alike (the threshold question)
