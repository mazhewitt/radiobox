# Ranker slice 4: confirm-the-guess dialogue for the ambiguous match band

Status: needs-triage
Reported: 2026-07-12
Reporter: mazda (slice 4 of 4; depends on [[03-unify-scoring-close-loopholes]])

## What

When ASR mishears a programme name, the box currently either auto-plays a
confidently-wrong show or refuses. The 2026-07-12 "the fit programme" →
FIT ज़िंदगी turn is the canonical case: one spoken round-trip ("Did you mean the
Food Programme?") costs ~2 s; playing the wrong show costs a stop, a retry with
different phrasing, and eroded trust.

This band has been designed-around and deferred at least three times:

- `2026-07-07-catalog-from-podcast-directory` design D6: phonetic hits must
  never auto-play; "a 'did you mean' dialogue over this band is a follow-on
  that needs the clarification-window work".
- The same design's phonetic false-positive audit: colliding candidates are
  acceptable *because* they can't auto-play — i.e. the band exists but has no UX.
- `.scratch/on-demand-catalog-index/02-provider-routing-index-probe.md`: the
  0.7–0.9 probe band should "route into confirm-the-guess instead of auto-play".

Proposal: matches that clear `min_plausible` but not `high_confidence` — and
*all* phonetic-assist hits — get a spoken confirmation ("Did you mean X?") with
a short listen window for yes/no, instead of auto-play or blind fallback.

## Open questions (why needs-triage)

1. **Does the clarification-window machinery exist yet?** This needs a
   turn-scoped follow-up listen (accept "yes/no/the other one") — check the
   state of the clarification/follow-up window work
   (`.scratch/conversation-state-object/DESIGN.md` may be the vehicle) before
   scoping. If there is no reusable window primitive, that's the real cost of
   this slice and it may deserve its own change first.
2. **Which paths route into it?**
   - LLM `llm_ranked` picks below high-confidence: confirm or trust the LLM?
     (Leaning: trust the LLM — it sees the titles; confirming every ambiguous
     turn gets annoying fast. Confirm only when the LLM's pick also scores <
     some floor, or when the LLM is in fallback.)
   - `fallback_deterministic` (Ollama down): always confirm rather than blind-
     playing index 0 — this converts the last month's failure mode into a
     question instead of a wrong show.
   - Phonetic-assist winners: always confirm (per D6's intent).
3. **Wording + interaction budget**: one confirm max per turn; a "no" should
   offer the next candidate or gracefully refuse ("Sorry — say the programme
   name again"), not loop.
4. **Timeout semantics**: silence in the window = treat as no / play anyway /
   refuse? (Leaning: treat as yes for high-band, refuse for phonetic — decide
   with real usage.)

## Suggested first step

Answer Q1 with a code check of the conversation-state / clarification work; if
the window primitive exists, promote this with a tight scope (fallback +
phonetic paths only, LLM-ranked exempt). If not, split: window primitive first.

## Where it lives (expected)

- `crates/radiobox-orchestrator/src/on_demand.rs:59-222` — where the RankDecision
  becomes a play; the confirm branch hangs off the same match
- speak/TTS path + turn-epoch supersession guard already used by the
  "Searching" announcement (`on_demand.rs:13` SEARCHING_ANNOUNCE_AFTER machinery)
- `.scratch/conversation-state-object/DESIGN.md` — candidate home for the window state

## Related

- [[03-unify-scoring-close-loopholes]] — defines the band this dialogue sits over
- [[01-ranker-dead-thinking-timeout]] — a working ranker shrinks how often this fires
- `.scratch/on-demand-catalog-index/02-provider-routing-index-probe.md` — its
  0.7–0.9 probe band routes here too
