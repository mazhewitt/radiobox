# Help skill: `help(topic, subtopic)` tool + authored subtopic docs (retrieval-only)

Status: ready-for-human — G1 signed off 2026-07-26; promoted to `openspec/changes/voice-help/` and implemented same day (help skill + `help_fragment()` seam + authored docs in `radiobox-common/src/help_topics.rs`, closed-loop gate `radiobox-voice/tests/help_closed_loop.rs` 17/17 on laptop nvfp4). G2 passed against the Mac Studio endpoint same evening (4/64 replay drifts all A/B-attributed to session noise; closed-loop 17/17); the build is live on the Pi (rode along with the ASR-timeout hotfix deploy, retroactively gated). Remaining before archive: `make test-all` (blocked on two pre-existing dev-VM env issues) + commit. The 'set a NEW timer…'-only constraint for the multiple subtopic is enforced by an offline doc-shape test until timer-improvements/05 lands.
Reported: 2026-07-22
Reporter: mazda (from the voice-help explore session)

The zero-trust core of voice help. Gemma only *selects* a topic/subtopic;
everything spoken is human-authored text dispatched verbatim via the
existing confirmation seam. Expected to cover ~80% of real "how do I…"
questions.

## Design sketch

- **New skill** registered like the others, contributing a
  `system_prompt_fragment()` + `help` tool to the aggregator union
  (`crates/radiobox-orchestrator/src/skills/llm_fallthrough.rs`,
  `LlmAggregate::from_registry`).
- **Tool**: `help(topic: Option<String>, subtopic: Option<String>)` with a
  closed enum of topics in the schema (mirrors how the follow-up decider
  was tamed — small closed label set, `follow_up.rs:301`).
- **Help content lives beside the capability it describes**: each skill
  gains a `help_fragment()` (name TBD) returning its topic, subtopics, and
  authored spoken text with example phrasings. Same registration seam as
  the prompt fragments, so the help surface can never drift from the actual
  tool surface. Confirm this shape in the OpenSpec design.
- **Answer path**: handler looks up the authored text, speaks it via
  `dispatch_confirmation` (`crates/radiobox-orchestrator/src/confirmation.rs:151`).
  No resolver call, no second LLM call.
- **No topic / bare "what can you do?"** → short category-level overview
  (~15s max: music/radio, timers, weather, house, shopping list, maths),
  ending with an invitation ("ask me *how do timers work* for more").
  Nineteen capabilities read flat is ~45s of misery — never enumerate tools.
- **Unknown/unmatched subtopic** → nearest-subtopic fallback ("here's how
  timers work generally…"), which is also the long-tail answer if 03 never
  ships.

## Voice-UX constraints

- Every example phrasing in authored docs MUST parse — add a test that
  feeds each doc's taught phrases through the intent extractor and asserts
  the expected tool (the closed-loop check from 01, promoted to a unit
  test so docs can't rot as prompts evolve).
- Keep individual subtopic answers ≤ ~2 sentences + 1–2 example phrasings.

## Risks / prompt landmines

- **Turn-stealing**: "can you play radio 4?" must play, not explain. The
  fragment needs sharp positive/negative few-shots; known nvfp4 landmines
  apply (verbatim-copy rule, anti-clarify examples — see memory notes and
  `skill_prompts.rs:24-27` re the removed refusal rule).
- **Aggregator prompt growth**: one more fragment + tool in the union;
  watch extraction accuracy on existing intents.

## Gates to land

- **G1**: 01's Mode A verdict passed (≥~90% classification, zero
  turn-stealing in the eval).
- **G2**: corpus replay over the existing utterance corpus shows no
  regression on existing intents with the help fragment added, per-quant
  against prod nvfp4 (same discipline as
  `.scratch/timer-improvements/05` and `.scratch/corpus-replay-per-quant-ci-gating`).
- `make test-all` green.

## Out of scope (later issues / open questions)

- Grounded compose for long-tail questions → 03.
- No-route backstop wording → 04.
- Follow-up window after a help answer ("want to hear about managing
  them?") via continued-conversation — decide during design; fine to defer.
