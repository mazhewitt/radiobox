# Fuzzy wake-prefix stripping — ASR variants of "Jarvis" survive and poison routing

Status: DONE — deployed and verified deployed 2026-08-02 (reconciliation pass): 0223249 is an ancestor of the Pi's
running orchestrator image (`radiobox-orchestrator:debian-bookworm-34a754f`).

## Comments

- 2026-07-25 (scratch-loop, sonnet implementer + critic pass): implemented as
  OpenSpec change `openspec/changes/fuzzy-wake-prefix-strip/`. Data table
  `FUZZY_WAKE_PREFIXES` in `wake_phrase.rs` (entries: `the day job is`,
  `your job is`, `my job is`, `good job`, `great jarvis`, `job is`, `javas`,
  `javis` — covers both small.en and medium.en renderings per issue 01's
  bench), start-anchored fuzzy pass runs BEFORE the regex pass for
  source=wakeword only; follow_up stays conservative. `stripped_fuzzy` +
  `fuzzy_removed` on the post-ASR log line for issue 06's audit. Critic
  blockers fixed: `play jarvis` entry REJECTED (would eat "play jarvis
  cocker"; rationale in proposal) with negative tests; integration test
  added in `tests/http_listen.rs` proving the handler wiring (fails with
  ollama_unreachable if the wiring is stashed). 17 new unit tests +
  first-word-uniqueness guard test. make test-local green ×2; VM test-all
  runs at end of loop.

## Problem

The wake-strip only removes literal/near-literal wake phrases. small.en
renders the spoken "Jarvis" as content words, which then reach the picker
and LLM as if the user said them (2026-07-24):

- `my job is resume.` → strip produced `is resume.` → aggregator →
  unknown_entity error (F2, turn `a647afb8`)
- `my job is resume playing.` → `is resume playing.` → routed to
  now-playing instead of resuming (F3, `8371d0e1`)
- `great jarvis, increased volume.` → `stripped=false` (nothing removed) →
  picker confidently chose bbc (F7, `0b15e7a1`)
- Also seen same day, harmless but telling: `great jarvis, play radio 4.`,
  `great jarvis pause.`, `good job, it was a play radio 4.`

69522a4 (`.scratch/voice-turn-mixup/01`) fixed the *follow-up* variant of
this ("hey jarvis," kept in follow-up transcripts). This issue extends the
same idea to first utterances and to phonetic ASR mangles.

## Direction

In the orchestrator's transcript-strip step (see
`radiobox_orchestrator::http::listen` post-ASR handling), before routing:

1. Strip a leading fuzzy wake-prefix: match the first ~3 tokens against a
   small set of known ASR renderings of "(hey/great/ok) jarvis" by phonetic
   / edit-distance similarity (e.g. "my job is", "great jarvis", "good job",
   "javas", "javis", "job is"). Corpus transcripts give the initial list;
   keep it a data table, not scattered regexes.
2. Log `stripped_fuzzy=true` with what was removed (span attr) so the
   nightly audit (issue 06) can watch for over-stripping.
3. Guard: only strip at utterance start, only when followed by remaining
   content; never strip the whole transcript (wake-phrase-only handling
   already exists — `wake.stripped_empty` short-circuit).

## Acceptance (TDD)

- Failing tests first, from the real transcripts above: each must strip to
  the clean command (`resume`, `resume playing`, `increase volume` — note
  "increased"→ leave inflection alone, routing just needs the prefix gone).
- Negative tests: "play the my job is done podcast" style content that
  legitimately starts with similar words must not be mangled mid-utterance;
  wake-phrase-only still short-circuits.
- `make test-local` then `make test-all` before done.
