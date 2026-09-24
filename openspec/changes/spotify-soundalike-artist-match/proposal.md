## Why

On 2026-09-23 "play love cat on Spotify" and "play wren on Spotify" played the wrong thing (a literal-string album/track) instead of the artists Luvcat and Ren. A voice interface has no spelling: ASR guesses one, and the artist step of the fallback heuristic only accepted `artists.first()` on an exact normalised match, so a popular sound-alike was never considered, and nothing logged what actually played. Source: `.scratch/search-improvements/16-spotify-soundalike-artist-names.md` (decided 2026-09-23, Maz: play, then say the name; strict exact-wins; logging in scope).

## What Changes

- The artist step checks every returned artist (limit 5) for an exact normalised match, not only the first.
- For artist requests only (not freeform `query` searches), with no exact match the most popular artist whose Double Metaphone code matches the query's is picked as a sound-alike (`SearchOutcome::PhoneticArtist`). Codes shorter than 2 characters never match; ties (equal or absent popularity) go to the earlier Spotify rank.
- A sound-alike pick plays at once and speaks "Playing <artist name>". Exact and other picks stay silent. BBC decision D2 (a sound-alike never plays without a yes) deliberately does not carry over to music.
- Strict: an exact match always beats a sound-alike (obscure "Wren" beats popular "Ren"). A popularity threshold waits for the new logs.
- The `spotify search attempt` line gains `picked_name`, `picked_kind`, `picked_uri`, `phonetic`, and `top_artist` (only when the artist steps did not take the pick).

## Impact

- Affected specs: `spotify-playback` (MODIFIED "Voice-initiated Spotify track, album, artist, and playlist playback").
- Affected code: `crates/radiobox-orchestrator/src/spotify/{search.rs,types.rs}`, `crates/radiobox-orchestrator/src/skills/spotify/play.rs`; new dependency `rphonetic`.
- Test fixtures are synthetic: there was no safe path to a real Spotify search response. The dev VM uses the Spotify mock, and minting a fresh token needs an interactive `make spotify-auth` login, a known landmine for the Pi's session (rotating-token reuse detection), so it is out of scope for an unattended change. Real-response check owed via the Pi logs (task 2.2): whether Spotify's top 5 actually contains Luvcat/Ren for these queries is settled by the new log fields on the Pi.
