# Spotify: let Kev choose from the whole shortlist, with "none of these"

Status: ready-for-agent (the measurement in "To do" steps 1 and 2 only: the real shortlists are now saved; the design stays a proposal until Maz has seen the table)
Priority: high once `19` has data
Reported: 2026-11-29
Reporter: mazda ("issues with choosing songs on spotify"); evidence pull, Kev probe and write-up by claude
Related: `04-spotify-side.md` §A and §C (this is that work, with its Gate 1 evidence now pulled), `18-song-by-artist-with-no-provider-plays-a-bbc-programme.md`, `16-spotify-soundalike-artist-names.md`, OpenSpec change `kev-ranker`

## What happened (Pi, 2026-11-01 to 2026-11-29, 32 turns that reached Spotify)

Six turns played the wrong thing; each was said again within 51 s or stopped within
10 s. One more picked the wrong thing and failed to play.

| Heard | Gemma filed it as | Played |
|---|---|---|
| "play red wine on spotify" | genre "red wine" | album "Red Wine" |
| "play red red wine on spotify" (twice) | artist or free query | album "Red Red Wine (EDM)" |
| "play red red wine on spotify by ub40" | album + artist | "The Best Of UB40 Volume I" |
| "…on spotify from u-ball" | album | a saxophone album with "Red Wine" in its title |
| "play night nurse on spotify" | artist | an artist called Night Nurse |
| "play fantastic by wham on spotify" | track | "Club Fantastic Megamix" (Fantastic is the album) |

Two causes, in order:

1. **The kind is guessed before the search.** Gemma decides track, album, artist,
   playlist or genre from the words (`skills/spotify/intent.rs:22-53`), and the search
   then only looks at that kind (`spotify/search.rs:503-573`). "Red Red Wine" filed as
   an artist can never find the song.
2. **The first result of that kind is played** (`resolve_outcome`,
   `search.rs:293-476`). Nothing compares a candidate with what was asked. There is no
   "none of these" and no "did you mean".

What already works and must keep working: artist requests by exact name (10 of 10);
garbled titles rescued by the free-text rung ("love hold terrorist apart by joy
division" → Love Will Tear Us Apart; "red red wine by ub14"); the sound-alike artist
step ("olivia deen" → Olivia Dean).

## Proposal

The same job Kev now does for BBC programmes:

1. Search the kinds together (`type=track,album,artist,playlist`, plus `show` when the
   words say podcast), with the structured query and, if that returns little, the free
   text one. Gemma still extracts the words; its choice of kind becomes a hint, not a
   filter.
2. Build one shortlist, each option written `kind: name — artist`.
3. Ask Kev one `choice` question with `none` last. Bands as for the BBC ranker, with
   their own thresholds: play, ask ("Did you mean Red Red Wine by UB40?"), refuse.
4. Deterministic rules stay in front of Kev where they are already right: an exact
   artist name with no title words plays the artist; the sound-alike step stays.
5. Popularity may break a tie between Kev's top two when they are the same title by
   different artists ("red red wine": UB40 0.31, Neil Diamond 0.28). It never lifts a
   candidate over the play threshold. (Already settled in `04` §A.)
6. If Kev does not answer, today's behaviour.

## What the probe shows, and does not (2026-11-29, Kev-4B, zero-shot)

`probe-2026-11-29/kev_spotify_shortlist.py`, part 3. Eleven requests from the logs,
each with a **hand-made** shortlist modelled on what was logged (the real lists were
not kept, hence `19`).

| Request | Kev's top | p |
|---|---|---|
| generals and majors by xtc | the track | 0.88 |
| red red wine from u-ball | Red Red Wine — UB40 | 0.89 |
| love hold terrorist apart by joy division | Love Will Tear Us Apart | 0.81 |
| the rolling stones | the artist (the box played an album) | 0.77 |
| this is wham | the playlist (the box played the artist) | 0.69 |
| red red wine by ub40 | the UB40 track (the box played a best-of album) | 0.57 |
| purple monkey dishwasher by the beatles (made up) | none | 0.71 |
| hard fork | the show | 0.44 |
| red red wine | UB40 track 0.31, Neil Diamond track 0.28, none 0.28 | split |
| night nurse | artist 0.29, Gregory Isaacs track 0.28 | split |
| **fantastic by wham** | **none 0.76** (the album Fantastic was in the list) | wrong |

Read: right and confident on 5, right but in the ask band on 2, correctly refuses the
made-up one, honestly split on the two that really are ambiguous, wrong on 1. That is
encouraging and it is not a measurement: the lists are mine, there are eleven, and
nothing was tuned.

## To do when `19` has delivered shortlists

1. Replay the November queries' real shortlists through Kev. Report, per request:
   was the right item in the list; Kev's choice and p; what today's code played.
2. Add must-refuse cases (misheard titles whose right answer is not in the list) so
   the refuse band has something to be cut on. The BBC spike used 20.
3. Decide from that table: thresholds; whether "search all kinds" brings the right
   item into the list for the six rows above; whether the ask band is usable (three
   "did you mean" in a row would be worse than today).
4. Then a change proposal (`/opsx:propose`), on the pattern of `kev-ranker`: the Kev
   client gains a second question; settings and bands are separate from the BBC
   ranker's; rank log lines carry `ranker="kev"`, the choice, p and band.

## Smaller things found on the way (not ticketed)

- "play the rolling stones" played the album Sticky Fingers. By the logs the extracted
  name lost its "the" and then failed the exact artist match. Not reproduced; the
  shortlist verdict would cover it, and a test with the article is worth adding there.
- `04` §C says the extraction has "no observed regression". The rows above are
  observed ones.

## Comments

**2026-11-30 (claude): the real shortlists exist.** `19` is deployed and November's 28
distinct searches are saved in `probe-2026-11-29/shortlists-replay-2026-11-30.jsonl`
(see `19`, Comments). Two things for the measurement:

- Every item's popularity is empty in the live answers, so proposal step 5 (popularity
  as a tie-break) has nothing to use. Measure without it and say what the split cases
  ("red red wine", "night nurse") do.
- The saved lists are one kind per search, as today's code searches. Step 1 of the
  proposal (all kinds together) needs its own searches; `search_spotify` can make them
  one kind at a time without touching the player, and the lists can be merged offline.
