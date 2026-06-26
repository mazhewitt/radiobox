# Change 3: picker last-turn-skill prior (topic-spanning follow-ups)

Status: deferred (triaged 2026-06-16) — Change 2 dependency now SHIPPED (archived 2026-06-25); remains deferred until topic-spanning follow-ups are prioritized
Reported: 2026-06-16
Reporter: mazda (captured from an `/opsx:explore` session)

## What

With the picker on, every turn is classified independently from the current
utterance text alone — there's no "the weather skill owns the next turn unless the
user changes topic." Once the `Conversation` entity exists (Change 1) and carries
`pending.skill` across a follow-up (Change 2), the picker can take the originating
skill as a **soft prior**, so a topic-spanning follow-up routes back to the right
skill.

This subsumes the former `scratch/continued-conversation-no-rewake/02-skill-ownership-across-turns.md`
(removed once Change 2 shipped; its four open questions are folded in below).

## Why deferred (out of the first cut)

The first cut (Change 2) is the **bounded** clarify-on-failure flow, where the
follow-up answers a *specific outstanding question* and resolves against
`pending.candidates` — it does not need the picker to track topic across turns. This
change only earns its place once **topic-spanning** follow-ups are a goal, e.g.:

- Weather: *"what's the weather"* → *"what about tomorrow?"* / *"and next week?"*
  (today: classified as `llm_fallthrough` → refusal or wrong tool).
- A future scoped skill (recipe mode): *"a bit more"*, *"the next step"*,
  *"stop here"* — the second turn is almost always a reference to first-turn state.

## Open questions (from the parent triage, to settle on promotion)

1. Should `claim` see a "previous-turn context" handle (last skill, last tool args)?
2. Should the picker prompt include the previous-turn skill as a soft prior?
3. Where does the prior live? — **answered by this collection: on the
   `Conversation` entity** (`pending.skill` / `last_turn`). See [DESIGN.md](DESIGN.md).
4. How does the prior interact with cross-skill "more" disambiguation ("more" after
   weather = more days; after recipe = more of an ingredient)?

## Dependencies

- **Change 2** (the entity must carry cross-turn context first).

## Spec deltas

- `skill-routing` — last-turn-skill soft prior in picker classification.

## Comments

(none yet)
