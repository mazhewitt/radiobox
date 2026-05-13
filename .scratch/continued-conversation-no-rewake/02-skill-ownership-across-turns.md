# Picker / skill ownership across continued-conversation turns

Status: needs-triage
Filed: 2026-05-13
Filed by: skill-claim-router-weather-spike (S3.5)

## What

S3.5 (`skill-claim-router-weather-spike`) carved out continued-conversation interaction as out-of-scope. With the picker now on, every turn is independently classified: the picker sees only the current utterance text and picks a skill id from one-line descriptions. There's no notion of "the weather skill owns the next turn unless the user changes topic."

When continued-conversation lands (the parent scratch issue), the picker design needs to grow a "last-turn-skill" hint, OR the per-skill `claim` could opt to claim a follow-up turn ("did you mean tomorrow?" routes to weather without needing the LLM picker).

## Why this matters

For weather specifically: a follow-up like "What about tomorrow?" or "And next week?" doesn't currently mention the weather. Today's picker would classify it as `llm_fallthrough`, the aggregator would fail to find a weather-shaped phrasing, and the user would get a refusal or a wrong tool.

For a future scoped skill (say, recipe mode S8), the multi-turn case is more critical — the second turn is almost always a reference to state established in the first ("a bit more", "the next step", "stop here").

## Open questions

1. Should `claim` see a "previous-turn context" handle (last skill, last tool args)?
2. Should the picker prompt include the previous-turn skill as a soft prior?
3. Where does the prior live — `OrchestratorContext`? Per-turn activations? An explicit conversation-state struct?
4. How does the picker prior interact with cross-skill disambiguation (e.g. "more" after weather means "more weather days", but after recipe means "more of an ingredient")?

## Linked work

- Parent: `.scratch/continued-conversation-no-rewake/README.md`
- Shipped: `openspec/changes/skill-claim-router-weather-spike/` (the slice this issue follows from)
- Related: `feedback_picker_as_overlay_not_replacement.md` memory
