# Pick an episode by topic, or from a spoken list

Status: ready-for-human — auto-play decided (D13); list size open; follow-on; wants 01's episode listing (with heard
flags: an unheard topic match should rank above a heard one).
Reported: 2026-09-11
Reporter: mazda ("I would like to hear different ones but I couldn't describe
what I wanted")

## What

Heard-aware play (01) and stepping (02) cover "another one" and "the one before". It does not cover "I want a different
one" when the listener has no idea what's in the feed. BBC Sounds solves this
with eyes: a scrolling list of topic titles. Two voice equivalents:

1. **By topic**: "play the More or Less about card shuffles" / "the one with
   the seagulls". Score the heard topic against each listing item's title +
   subtitle (+ description) with the resolver's existing `scoreTitle`. The
   feed text is rich enough (segment lists with guests), so this should hit
   often. Confident match plays; ambiguous match falls into the existing
   `PickFrom` clarification with the top 2–3 titles.
2. **From a list**: "what other More or Less episodes are there?" speaks the
   newest three titles (about 10 s) and opens the follow-up window; the reply
   resolves against the offered set, exactly as `PickFrom` already does.

Neither needs the LLM in the selection path.

## Decided

A confident topic match auto-plays and names the episode; only ambiguous
matches fall into `PickFrom` (D13).

## Open questions

- How many titles to speak, and does "more" page down the list?
- Should the topic search span older than the 50-item cap in 01?

## Comments

(none yet)
