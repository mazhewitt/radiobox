# Explicit stepping: `episode` selector on `play_audio`

Status: ready-for-human — builds on 01 (listing, cursor, play-by-pid). Promote
with 01 or as its follow-on change.
Reported: 2026-09-11
Reporter: mazda (real failure: finished the latest More or Less, could not ask
for the one before)

## What

Make these work for any RSS-backed (tier 1) programme:

| Utterance | Selector | Anchor |
|---|---|---|
| "play the previous More or Less" / "the one before" / "an older one" | `RelativeOrdinal(Prev)` | playing item |
| "play the next More or Less" (while on an older one) | `RelativeOrdinal(Next)` | playing item |
| "play the one before" (no programme named, on-demand BBC playing) | `RelativeOrdinal(Prev)` | playing item's programme |
| "play last Saturday's More or Less" / "More or Less from yesterday" | `RelativeDate` | feed pubDate, nearest on-or-before |
| "play the latest More or Less" | `AbsoluteOrdinal(1)` | feed |

Anything else in `episode` → `Unrecognised` → today's behaviour (newest).

## Design sketch

1. **Orchestrator: `episode` field on `play_audio`.** Same extraction rule as
   `play_spotify.episode` (`skill_prompts.rs:658`): verbatim token, stripped of
   "the"/"episode"/"one". Add the bare-programme forms ("the one before",
   "the previous one") as regex claims on the `bbc` skill so they never hit
   the LLM. Move `classify_episode_selector` + `parse_relative_date` out of
   `spotify/` into a shared module; BBC path maps bare numbers to
   `Unrecognised` (D3).
2. **Cursor, listing and play-by-pid come from 01.** Relative selectors
   anchor on `PlaybackState.episode_pid`; a restart loses the cursor and
   they speak the nothing-playing miss. Stepping skips nothing: "the one
   before" is the adjacent item whether or not it is heard — the heard
   flags are for 01's question, not for stepping.
3. **Orchestrator selection**, mirroring `resolve_show_episode`: fetch the
   listing, locate the cursor, step / index / date-match, then play by
   `episode_pid`. Misses speak "I couldn't find that episode" and do not
   play (Spotify D5). Edition filtering per D10.
4. **Spoken confirmation names the episode**, e.g. "Playing More or Less,
   Is every card shuffle unique?", so the user can tell which one landed —
   the feed title is the only identity the BBC gives an episode. A stepped-to
   episode with a saved position resumes and adds "from N minutes in" (01,
   D1) — stepping back to something you half-heard is the main resume case.

## Decided

"Next" while already on the newest episode **asks**: "That's the newest one.
The one before is X, shall I play it?" — the same one-candidate window 01
introduces (D12). Stepping stays within the anchor's edition (D10).

## Out of scope

- Resume / position memory (D1).
- Tier 3 brands: `children.json` is page-1-alphabetical for big brands
  (`brandEpisode.ts:202`), so relative stepping there is unreliable. First
  cut: selectors on a tier 3 candidate speak the not-found miss.
- Making bare `next`/`previous` playback verbs step episodes. Keep the
  "nothing to skip on the radio" refusal; the phrasings above are the
  interface. Revisit once we see real utterances in the activations buffer.

## Test surface

- `classify_episode_selector` shared-module unit tests (existing Spotify
  ones move, plus BBC number→Unrecognised).
- Resolver unit: listing parse from the `tier1Rss` fixture; `/play/chosen`
  with `episode_pid` selects the matching item; unknown pid → typed error.
- Orchestrator unit: step/date/miss against a canned listing with a cursor;
  cursor absent → nothing-playing miss; mixed-edition stepping per decision.
- Routing corpus rows for the bare forms ("the one before").
- `make test-all` leg: play More or Less, then "play the one before", assert
  the resolver state's `episode_pid` changed to the second item's pid.

## Comments

(none yet)
