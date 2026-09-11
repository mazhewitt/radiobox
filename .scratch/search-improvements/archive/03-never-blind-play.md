# Stage 2: never blind-play — the two paths that guess with no opinion

Status: **promoted 2026-07-28** to `openspec/changes/archive/2026-09-11-resolution-verdict-and-confirm/` (archived 2026-09-11, all 32 tasks complete; main specs synced)
(jointly with [[05-resolution-verdict-and-confirm]], as one change). **Group 1 — the
`phonetic` flag plumbing — is implemented and green**; groups 2–5 (the verdict type, the
`Ambiguous` routing and relabel, the first production `PickFrom`, answer re-entry) are
tracked in that change's `tasks.md`. Two things changed on promotion:

- The **interim refusal is not shipping at all.** The task groups are sliced so 1–3 are
  behaviour-preserving (group 3 routes both paths to `Ambiguous` and relabels the logs
  while `Ambiguous` still plays its pick, which buys the trigger-rate measurement) and
  behaviour changes only in group 4, where the dialogue arrives in the same step that
  stops the blind play. So the window this file's "sequencing caution" warns about never
  opens.
- The **index leg is flagged too.** This file predates the programmes-index leg;
  `programmesIndexSearch` has a second phonetic pass over a corpus ~5x the directory's.
  Flagging only `tier1Search` would leave the larger collision surface unprotected, so
  both legs set the flag.

Original status line, kept for the reasoning: ready-for-agent — **merged into [[05-resolution-verdict-and-confirm]];
ship them as one change** (decided 2026-07-26). These two paths are that slice's
only confirm triggers, so splitting them would open a window where an Ollama
outage takes on-demand search dark for no benefit. The interim "refuse instead of
play" described below is therefore **not** shipping on its own — both paths go
straight from blind-play to asking a question.

The `phonetic` flag half is inert plumbing (it changes no behaviour by itself) and
may still land early if that helps sequencing.
Reported: 2026-07-26
Reporter: claude (architecture review of the whole search surface)

## What

Two places in the BBC path play a candidate the system has **no positive opinion
about**. Neither is a tuning question — in both cases the code has already
concluded it doesn't know, and then plays something anyway.

### Bug 1 — `fallback_deterministic` blind-plays index 0

When Ollama is unreachable, `classify_llm_outcome` plays `subset[0]`
(`on_demand.rs:44`) as long as *something* cleared `min_plausible` (0.4). This is
the path that served *Farming Today* for "the today programme" for a month, and
it accounts for most of the wrong serves in the programme README's evidence table
— including several "correct" ones that were pure luck.

The guard that already exists is good and should be kept: if **nothing** cleared
`min_plausible`, it refuses (`fallback_low_confidence`). The gap is the band above
it, where a 0.41 candidate plays exactly like a 1.0 one.

This is the single best first confirm call site, because there the system
genuinely has no opinion — no threshold needs choosing to justify asking.

### Bug 2 — phonetic hits can auto-play, contradicting D6

`2026-07-07-catalog-from-podcast-directory` design D6 promised phonetic
(Double Metaphone) matches would never auto-play:

> "Auto-playing on sound-alike alone is exactly the wrong-show failure the journey
> map flagged; a 'did you mean' dialogue over this band is a follow-on that needs
> the clarification-window work."

**That promise is not enforced.** The structural half is real — the phonetic pass
only runs when nothing reached `HIGH_CONFIDENCE` by token overlap
(`mergedSearch.ts:149-167`), so it can never win the catalog short-circuit. But
once `toCandidate(phon.entry)` puts it in the merged list it gets
`source: 'tier1'` exactly like a token match, and there is **no `phonetic` flag on
`Candidate`** (`vpidExtraction.ts:12-21`), so nothing downstream can tell it apart.

Two ways it auto-plays today:

1. The LLM ranker picks it → `llm_ranked` → plays, no confirmation.
2. Ollama is down and it happens to be top-scoring at ≥ 0.4 →
   `fallback_deterministic` → plays.

D6's own false-positive audit found **14.3%** of the eligible directory has at
least one distance-≤1 collision to a differently-titled show, so this is not
theoretical.

## Approach

1. **Add `phonetic: boolean` to the resolver `Candidate` DTO** and set it in the
   phonetic branch of `tier1Search`. Mirror the field on the orchestrator's
   `Candidate` (`ranking.rs:19-28`), defaulting to `false` so an old resolver's
   payloads stay safe (same deploy-ordering property `score_or_zero` already has).
2. **Route both paths away from blind play.** Until
   [[05-resolution-verdict-and-confirm]] lands, that means refusing:
   - `fallback_deterministic` → refuse (fold into `fallback_low_confidence`, or a
     new `fallback_no_opinion` label so the two stay distinguishable in Loki).
   - any candidate with `phonetic: true` chosen by *any* path → refuse.

   When stage 3 lands, both become `Ambiguous` and open a `PickFrom` instead. The
   refusal is the interim, not the destination — "sorry, I couldn't find that" is
   strictly better than confidently playing the wrong show, and it's one line to
   change again later.

**Sequencing caution:** refusing `fallback_deterministic` makes an Ollama outage
much more *visible* (silence instead of wrong-but-plausible audio). That's correct
behaviour, but it raises the stakes on [[01-verify-ranker-live-in-prod]] — settle
the gate first, or ship these two together with stage 3 so the refusal is short-lived.

## Test surface

- `on_demand.rs` unit tests around `classify_llm_outcome` — the existing matrix
  already covers `below_min_plausible`; add the "Ollama down, plausible candidate
  present → refuse (not play)" case, which currently asserts the opposite
  (`on_demand.rs:268-273` is the neighbouring test).
- Resolver unit test: a phonetic-branch hit carries `phonetic: true` and a token
  hit does not (`resolver/tests/unit/mergedSearch.test.ts` — see
  [[09-mergedsearch-test-flake]], fix that first).
- Orchestrator: a `phonetic: true` candidate is never returned as a play, on both
  the `llm_ranked` and fallback paths.
- Deserialisation: a candidate payload with no `phonetic` field parses as `false`.

## Where it lives

- `crates/radiobox-orchestrator/src/on_demand.rs:35-46` — `classify_llm_outcome`
- `crates/radiobox-orchestrator/src/ranking.rs:19-35` — `Candidate`, `score_or_zero`
- `resolver/src/resolver/vpidExtraction.ts:12-21` — `Candidate` DTO
- `resolver/src/mergedSearch.ts:149-167` — the phonetic branch
- `resolver/src/mergedSearch.ts:46-53` — `toCandidate`

## Related

- [[01-verify-ranker-live-in-prod]] — how often the fallback path actually fires
- [[05-resolution-verdict-and-confirm]] — where both paths should eventually land
- [[09-mergedsearch-test-flake]] — flakes the exact test file this edits
