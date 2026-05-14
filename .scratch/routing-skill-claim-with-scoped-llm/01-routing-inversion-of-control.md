# Routing/dispatch: invert control — skills claim, then LLM routes; per-skill prompt + toolset

Status: resolved
Reported: 2026-05-13
Resolved: 2026-05-13
Reporter: mazda

## Resolution

Resolved across two OpenSpec slices:

- **S3.5** (`openspec/changes/archive/2026-05-13-skill-claim-router-weather-spike/`) — trait widened with `claim` + `dispatch` + `description`, `SkillPickerRouter` overlay landed, weather migrated to scoped LLM call. Eval-matrix tied on accuracy with weather mean latency 8.1s → 4.0s.
- **S3.6** (`openspec/changes/scoped-dispatch-bbc-timer-shopping/`) — same pattern extended to `bbc`, `timer`, `shopping_list`. Two architectural invariants from S3.5's retro promoted into the `skill-routing` spec: (a) the picker advertises only skills with a real scoped `dispatch`, (b) the aggregator retains every picker-advertised skill's tools as the audio-only / picker-failure safety net (see [[feedback_picker_as_overlay_not_replacement]]).

Final shape: claim phase (cheap, no I/O) → picker LLM (text-only, `{id, description}` only) → scoped LLM (one skill's prompt fragment + tool subset). Three `route_path` outcomes: `claimed`, `picker_routed`, `aggregator_fallthrough`. File kept as a historical record of the original framing; future work tracked in roadmap S3.6 and S4.

## Description

The orchestrator's skills router (`crates/radiobox-orchestrator/src/skills/mod.rs`)
already walks `try_dispatch` in registration order with `LlmFallthroughSkill` as
the fallthrough slot, so the *shape* the user is asking for ("skills claim first,
LLM only if nobody claims") exists structurally. The gap is at the next level
down:

1. **The LLM step is a single global tool-call**, not a "which skill?" router.
   `LlmFallthroughSkill::try_dispatch` calls `radiobox_voice::intent`, which
   runs one chat with one system prompt and the full `tool_definitions()` set
   (`crates/radiobox-common/src/tool_schemas.rs` — BBC playback, timers,
   weather, shopping list, stop, now-playing all mixed together). The model
   gets a fat toolset and one generic prompt every turn, and the dispatch
   trampoline (`dispatch_resolved` in
   `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs:86`) then
   demuxes by `ResolvedPlayable` variant back to the owning skill.

2. **Skills don't own their own LLM sub-calls.** A skill that needs LLM
   reasoning today either piggy-backs on the global tool-call (weather, which
   `weather.rs:4` flags as "Gemma-routed, no closed-vocab regex") or makes
   an ad-hoc `ollama::chat_text` call inside its handler. There is no
   per-skill `system_prompt + tools` contract.

3. **`try_dispatch` is regex-only in practice.** `BbcSkill::match_regex`,
   `StopEverythingSkill`, `PlaybackControlSkill` etc. all use closed-vocab
   regexes. Anything that needs paraphrase tolerance has no choice but to
   abstain and let the monolithic fallthrough handle it — so the toolset
   keeps growing centrally and the per-skill claim layer stays underused.

## What "inversion of control" means in this context

The proposal is to push routing intelligence into the skills rather than
into one shared LLM prompt:

- **Claim phase (no LLM)**: each skill exposes a cheap classifier — regex,
  keyword set, structured heuristic, embedding match, whatever it likes.
  First skill to claim wins. This is roughly what `try_dispatch` already is,
  but today's skills only use regex; the contract should explicitly allow
  richer claim logic without forcing the skill to actually *dispatch* on the
  same call.

- **Disambiguation phase (small LLM)**: if no skill claims, a router-level
  LLM call asks "which skill should handle this utterance?" given just the
  skills' one-line descriptions — not their tool schemas. Output is a skill
  id, not a tool call. Cheap, narrow prompt, doesn't grow as new tools are
  added.

- **Skill-internal LLM (scoped prompt + toolset)**: once a skill owns the
  turn, *it* decides whether to call the LLM and with what schema. The
  weather skill ships a weather-only `tools=[weather_query]` schema and a
  weather-specific system prompt; the timer skill ships its own
  `start/cancel/pause/resume/extend/query` schema; BBC ships its
  audio-resolution schema. No skill sees another skill's tools.

This is the actual inversion: the global "pick a tool from the big list"
gets replaced by a global "pick a skill" + per-skill "use my tools however
I want."

## Why it's worth doing

- **Prompt and toolset bloat.** `tool_definitions()` is the union of every
  skill's surface. Every new capability widens what every utterance's
  fallthrough call has to consider, which is both a token cost and an
  accuracy cost — gemma4:e4b already mis-routes weather as "quieter" and
  "pause the timer" as cancel (see `.scratch/asr-misroutes-quieter-as-weather/`
  and `.scratch/gemma-misroutes-pause-the-timer-as-cancel/`); a fatter
  toolset doesn't help.

- **Skill independence.** Today a skill author can't ship a feature
  end-to-end without editing `radiobox_common::tool_schemas`,
  `radiobox_voice::tools::tool_call_to_command`, `ResolvedPlayable`, and
  `dispatch_resolved`. The seam is wrong: the skill should own its tool
  schema, its prompt, and its dispatch — the router should only need a
  skill id and a description.

- **Per-skill model choice becomes possible.** Some skills want
  gemma4:e4b (warm, on Studio, see `feedback_piggyback_warm_gemma`);
  some could run on a smaller local model; some don't need LLM at all.
  A scoped per-skill LLM call makes that choice local instead of forcing
  every skill onto the global resident model's prompt.

- **Test surface shrinks per skill.** Weather's tests don't need to assert
  about timer tools leaking into the prompt; timer's tests don't need to
  consider weather. Today they share `tool_definitions()` and changes
  ripple.

## Why now isn't obviously the right time

- The `wake-loop-four-dispatch-paths-refactor` issue is gated on Slice 9 /
  XVF3800 AEC for similar "measure first, refactor second" reasons.
  This issue is on the orchestrator side and doesn't have a hardware
  dependency, but it does share the spirit: the current shape was reached
  by accretion (BBC → +timers → +shopping → +stop → +now-playing
  → +weather), and the right factoring is probably easier to see after
  one or two more skills land.

- The known misroutes above are arguably "fix the prompt" problems first.
  A refactor that just rearranges the seams without measurably moving the
  misroute rate would be churn.

## Proposed direction (sketch — not committed)

```
SkillRouter:
  for skill in skills:
    if claim = skill.claim(utt):     # cheap, no LLM
      return skill.dispatch(ctx, utt, claim)

  # nobody claimed — ask the LLM which skill
  skill_id = llm_pick_skill(utt, skills.map(|s| (s.id(), s.one_liner())))
  return skills[skill_id].dispatch(ctx, utt, ClaimSource::LlmRouted)

Skill (per-skill):
  - claim(utt) -> Option<Claim>          # regex / keyword / heuristic
  - dispatch(ctx, utt, claim) -> Outcome # may call LLM with skill-owned
                                         # system_prompt + tools internally
```

Open questions to resolve before promoting:

- Is "pick a skill" actually cheaper/more accurate than "pick a tool"? The
  global model already does the second; we'd need a small eval set
  (the misroute scratch issues are a good seed) to show the former wins.
- Do skills need to share *any* tools (e.g. a generic "cancel" / "stop"
  primitive) or does each one redefine its own? Pure isolation is cleaner
  but might duplicate the stop-everything semantics.
- How does this interact with continued conversation
  (`.scratch/continued-conversation-no-rewake/`)? If a skill "owns" a turn,
  does it own subsequent turns until it releases?

## Tests / properties to preserve

- `crates/radiobox-orchestrator/src/skills/router_tests.rs` covers the
  walk-then-fallthrough property — the new router should keep that.
- The per-skill regex tests (`bbc::tests`, `weather::tests`, timer tests)
  should keep passing as the "claim" path.
- Existing tool-call contract tests
  (`tool_schemas::tests::tool_names_match_contract`) become per-skill
  contract tests against each skill's owned tool schema instead of one
  flat list.

## Related

- `crates/radiobox-orchestrator/src/skills/mod.rs:SkillRouter`
- `crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`
- `crates/radiobox-common/src/tool_schemas.rs` (the monolithic toolset)
- `.scratch/asr-misroutes-quieter-as-weather/`
- `.scratch/gemma-misroutes-pause-the-timer-as-cancel/`
- `.scratch/wake-loop-four-dispatch-paths-refactor/` (satellite-side
  parallel — different layer, similar "many ad-hoc paths, unify later"
  shape)
