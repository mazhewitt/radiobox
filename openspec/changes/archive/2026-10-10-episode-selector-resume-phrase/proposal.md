## Why

On 2026-10-10 "play from our own correspondent where I left off" extracted `episode = "where i left off"`. The BBC selector classified that as a topic phrase, found no matching episode (`no_topic_match`) and refused, although the same request without the phrase resumed the episode at 1167 s. Source: `.scratch/bbc-resume-after-pause/02-where-i-left-off-classified-as-topic.md`.

## What Changes

- Add a **resume phrase** class to the BBC (`Numerals::Reject`) episode selector, checked before the date and topic classes: a whole-token match after normalisation and one optional leading `from`/`at`/`back`.
- A resume phrase plays the programme's cursor episode by pid from its own `resume_from_s` and names it ("Playing <programme>, <title>, from N minutes in"). It logs `episode.decision = "resume"`.
- With no cursor, or on a Tier 3 pick, a resume phrase behaves as no selector (never a miss). The listing-unavailable fallback is unchanged.
- Spotify (`Numerals::Accept`) is byte-identical: these phrases stay unclassifiable there.

## Capabilities

### Modified Capabilities

- `episode-navigation`: §"An episode selector on a play request picks a specific episode of a programme" gains the resume phrase class and its behaviour.

## Impact

Orchestrator only: `episode_selector/mod.rs`, `on_demand_plan.rs`, plus an exhaustive-match arm in `skills/spotify/episodes.rs`. No resolver route or response-shape change.
