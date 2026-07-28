# Stage 2: one resolution verdict, and turn on the dialogue that already exists

Status: **promoted 2026-07-28** to `openspec/changes/resolution-verdict-and-confirm/`
(jointly with [[03-never-blind-play]], as one change). Group 1 (the `phonetic` flag) is
implemented; groups 2–5 are in that change's `tasks.md`. Promotion was forced by a spec
conflict rather than chosen: `content-resolution`'s shipped scenario *"Ollama unreachable
falls back to deterministic first-pick"* mandates the exact blind-play this slice removes,
so it needed a MODIFIED delta, not a code edit. Original status line follows.

Status: ready-for-agent — **all three decisions settled 2026-07-26** (see
Decisions below); this had blocked the slice four times. The old blocker ("does
the clarification window exist?") is answered too: yes, and it's unused.
**Now merged with [[03-never-blind-play]]** — they ship as one change, because
03's two paths are this slice's only callers. Good candidate for promotion to an
OpenSpec change.
Reported: 2026-07-12 (as `on-demand-search-accuracy/04-confirm-the-guess`)
Reporter: mazda; re-scoped 2026-07-26 to both providers after the architecture review

## What

When the box isn't sure, it should ask. Today it either auto-plays a confidently
wrong thing or refuses flatly — there is no third branch anywhere:

- **BBC**: trace `on_demand.rs:112-189`. Every arm of the `RankDecision` match
  produces a played candidate or an early `Err(UnknownEntity)`. A mid-band
  candidate that the LLM likes plays with no score floor at all
  (`on_demand.rs:159-172`) — a 0.41 candidate plays exactly like a 1.0 one.
- **Spotify**: `SearchOutcome` is `Pick | Empty`. It plays index 0. See
  [[04-spotify-match-confidence]].

This has been designed-around and deferred at least four times:

- `2026-07-07-catalog-from-podcast-directory` D6: phonetic hits must never
  auto-play; "a 'did you mean' dialogue over this band is a follow-on that needs
  the clarification-window work".
- The same design's phonetic false-positive audit: colliding candidates are
  acceptable *because* they can't auto-play — i.e. the band exists but has no UX.
- [[02-provider-routing-index-probe]]: the 0.7–0.9 probe band should "route into
  confirm-the-guess instead of auto-play".
- The original slice-4 issue, parked on "does the window primitive exist?".

## The machinery is already built and has zero callers

This is the finding that changes the cost estimate. The closed, candidate-backed
clarification path is **complete, end to end**:

- `ClarificationKind::{WhichStation, WhichProgramme, PickFrom}` — documented as
  closed and candidate-backed (`radiobox-voice/src/skill.rs:96-105`)
- `Clarification { candidates: Vec<Candidate{id,label}>, original_query,
  prompt_spoken, rounds_used }` (`skill.rs:141-158`)
- `SkillOutcome.follow_up: Option<FollowUp>` — the per-skill opt-in, with a
  documented mutual exclusion against `confirmation` (`skill.rs:198-207`)
- The decider builds a closed prompt listing candidates by id, parses
  `answer:<id>`, and **validates the id against the offered set** so the model
  can't hallucinate one (`follow_up.rs:191-202`, `:350-351`)
- `RunAnswer { skill, candidate }` re-enters the originating skill on a new epoch
  (`http/listen/follow_up.rs:145-192`)
- Round-capping (`rounds_used`), window deadline, "discard keeps listening
  without consuming the round", epoch supersession, duck/restore — all handled

A grep for production constructors of any closed kind returns **nothing**. The
only clarifications ever constructed are the *open* `RepeatThat` ones
(`bbc.rs:349-370`, `spotify/resume.rs:110-131`), and the BBC one fires on
*extraction* failure, before resolution ever happens.

So this slice is mostly **wiring, not building**.

## Approach

**1. A provider-neutral verdict.** Today each skill collapses to play-or-fail
privately. Replace that with one shared shape:

```
Confident(pick)                → play (today's fast path, untouched)
Ambiguous { pick, alternatives } → PickFrom clarification
Nothing                        → refuse
```

This is a small type, but it's the thing that doesn't exist and can't be faked:
it's what makes "ask when unsure" one behaviour instead of three.

**2. Both shortlists are already in hand at the decision point.** No new fetching:

- BBC: `on_demand.rs:146` already materialises
  `let subset: Vec<&Candidate> = indices.iter().map(|&i| &candidates[i]).collect();`
  — ordered, scored, deduped. Maps onto `Clarification.candidates` directly
  (`programme_id` → `id`, `title` → `label`).
- Spotify: `limit=5` is fetched and four are discarded (`search.rs:154-158`).

**3. Plumb `follow_up` back up.** `dispatch_audio` (`bbc.rs:434-495`) currently
returns `follow_up: None` on both arms. That's the main missing wire.

**4. Answer re-entry.** `RunAnswer` re-enters the skill with the candidate's
**label** as utterance text. For BBC that means re-searching by exact catalogue
title, which scores 1.0 and deterministic-clears — correct, but it costs a second
scoped-LLM call and resolver round trip. Acceptable for a first cut; a
candidate-id-carrying path is the obvious follow-on if it feels slow.

## Decisions (settled 2026-07-26)

**D1 — Which paths confirm? → Trust the LLM; confirm only the no-opinion paths.**
The ranker's pick always plays, whatever it scores. Confirmation fires on exactly
two triggers, both from [[03-never-blind-play]]:

- `fallback_deterministic` — Ollama unreachable, so no opinion was ever formed
- any candidate flagged `phonetic: true` — a sound-alike, per D6

Rationale: the ranker is the *best*-judged component in this path, not the worst.
Its prompt already refuses rather than picking the least-bad option ("a wrong
programme is worse than none"), and run uncapped against the real prod misses it
got them right — Today for "the today programme", a correct refusal for "miles
david". Flooring it would second-guess the one part with good judgement and add
round-trips to turns that were going to be correct.

**Contingent on [[01-verify-ranker-live-in-prod]].** If the gate shows the ranker
is dead, revisit — a score floor becomes much more attractive when the LLM isn't
actually running.

**D2 — What does silence mean? → Refuse.** The window closes and nothing plays.
Because D1 confines confirmation to no-opinion paths, treating silence as tacit
yes would be blind-play with added latency, and would break the guarantee that a
sound-alike never plays without a human saying yes. Accepted costs: a distracted
user gets nothing and starts the turn over, and an Ollama outage reads as silence
rather than as wrong-but-plausible audio.

**D3 — How chatty? → Dissolved by D1.** There is no band left in the confirm path.
Both triggers are categorical — Ollama is up or down, a candidate is phonetic or
it isn't — so there is no width to tune. One confirm max per turn stands, already
enforced by `rounds_used`.

**Still open, deliberately:** whether *Spotify* ever confirms. That needs
[[04-spotify-match-confidence]] first — Spotify currently cannot express
uncertainty at all, so there is nothing to trigger on.

## Wording and interaction budget

One confirm max per turn. A "no" should offer the next candidate **or** gracefully
refuse ("Sorry — say the programme name again"), not loop. A spoken round-trip
costs ~2 s; playing the wrong show costs a stop, a retry with different phrasing,
and eroded trust.

## Test surface

- Unit: verdict mapping per band, per provider.
- The first production `PickFrom` constructor — assert `candidates` is non-empty
  and `confirmation` is `None` (the documented mutual exclusion; `/listen`
  `debug_assert!`s it).
- End-to-end: an ambiguous query opens a window; `answer:<id>` plays that
  candidate; an out-of-set id is discarded; silence hits the D2 behaviour;
  supersession by a new wake mid-window cancels cleanly.
- Regression: a `DeterministicClear` / catalog-short-circuit turn must **not**
  open a window (the fast path stays silent and fast).

## Where it lives

- `crates/radiobox-orchestrator/src/on_demand.rs:112-189` — where `RankDecision`
  becomes a play; the confirm branch hangs off the same match
- `crates/radiobox-orchestrator/src/skills/bbc.rs:434-495` — `dispatch_audio`,
  currently `follow_up: None` on both arms
- `crates/radiobox-voice/src/skill.rs:88-170` — `ClarificationKind`,
  `Clarification`, `FollowUp`
- `crates/radiobox-orchestrator/src/follow_up.rs:170-230` — `classify`, answer validation
- `crates/radiobox-orchestrator/src/http/listen/follow_up.rs:145-192` — `RunAnswer`
- `crates/radiobox-orchestrator/src/spotify/search.rs:218-374` — Spotify's cascade

## Related

- [[03-never-blind-play]] — the two no-opinion paths; the natural first callers
- [[04-spotify-match-confidence]] — hard prerequisite for covering music
- [[02-provider-routing-index-probe]] — its 0.7–0.9 band routes here
- [[01-verify-ranker-live-in-prod]] — a working ranker shrinks how often this fires
