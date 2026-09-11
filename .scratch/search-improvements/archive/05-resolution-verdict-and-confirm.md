# Stage 2: one resolution verdict, and turn on the dialogue that already exists

Status: **promoted 2026-07-28** to `openspec/changes/archive/2026-09-11-resolution-verdict-and-confirm/` (archived 2026-09-11, all 32 tasks complete; main specs synced)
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

## Comments

### 2026-07-28 — the confirm layer is built; the phonetic trigger looks rare in practice

Groups 1–5 landed (`ba6b8ca0`, `5f8d96e8`, `658614f4`, `948773e6`, `888cfb3e`).
D6 is now enforced: a sound-alike cannot auto-play. But the **first voice test on
the VM produced a finding worth more than the test itself**.

**What happened.** Spoken "play moral less" three times against a VM running the
new code. Two attempts were normalised by ASR to `more or less` — a real phrase —
which token-matches at 1.0 and correctly takes the deterministic-clear fast path.
The one attempt ASR heard as `moral less` produced:

```
rank_path="llm_ranked" chosen_title=Moral Maze confirm_trigger="none"
llm_reason="The title 'Moral Maze' directly relates to the query 'moral less'"
```

Correct by design. `More or Less` was in the candidate set as the phonetic match,
but the ranker chose `Moral Maze` — the *token* match, which genuinely contains
"moral" — and confirmation fires only when the **chosen** candidate is the
sound-alike (D1: the ranker's pick is trusted). Nothing is broken.

**The finding.** Replaying the README's prod evidence table — real ASR output
observed on the Pi over a month — through the shipped scorer and the real
1,004-entry directory:

```
for my own correspondent  token 0.50 → From Our Own Correspondent
                          phonetic d1 → From Our Own Correspondent   (SAME entry → no flag)
miles david               no phonetic match
the charge of his death   no phonetic match
the today programme       no phonetic match
the fit programme         no phonetic match
nioni                     no phonetic match
```

**Zero of the observed prod mishearings would fire the phonetic trigger.** Two
independent reasons, and the second was not anticipated anywhere in this issue:

1. ASR normalises toward real titles, so it emits few sound-alikes to begin with.
   D6's 14.3% audit measured collisions *within the directory*; that is a
   different quantity from what the ASR actually produces at the microphone.
2. **The flag only sets when the token pass and the phonetic pass pick DIFFERENT
   entries.** When both land on the same programme — the common near-miss case,
   e.g. "for my own correspondent" — the candidate dedupes and carries
   `phonetic: false`. Arguably right (it is the right programme, found twice) but
   it means the trigger needs genuine *divergence*, not merely a mishearing.

**What this implies, stated but not decided.** The dominant real failure mode in
the evidence table is a *token* mis-match — 0.5-scoring candidates landing on the
wrong show (Farming Today for "the today programme") — which D1 deliberately
routes to the ranker and trusts. So of the two confirm triggers, the one that
covers the observed failures is `no_opinion` (Ollama down), not `phonetic`. That
makes group 3's Loki measurement the thing to look at before extending the
dialogue: **measure both trigger rates in prod before deciding whether the
phonetic half earns its keep, or whether the band that actually needs confirming
is the mid-scoring token match D1 currently trusts.** Do not re-open D1 on this
evidence alone — it is one household, eleven utterances, and the ranker got
several of them right.

**Task 5.4 is not achievable as written.** It asks for a forced Ollama outage
plus a spoken query reaching the merged path. With Ollama down the *scoped intent
extraction* fails first (it is itself an Ollama call), so the turn hits the
pre-existing extraction-failure clarify and never reaches the ranker. The one
route that skips extraction — the catalog probe — ends in a deterministic clear,
which plays by design. The `no_opinion` trigger therefore has no voice-reachable
path with Ollama fully stopped; it is covered by automated tests instead.

### 2026-07-28 — the human check PASSED: D6 enforced live, heard aloud

After three attempts that ASR normalised (see above), `"play the arch-ers"`
survived transcription and produced the first live confirmation this system has
ever asked:

```
21:48:25  raw_transcript=hey jarvis, play the arch-ers.
21:48:28  rank_path="llm_ranked" chosen_title=The Archers
          below_min_plausible=true  confirm_trigger="phonetic"
21:48:28  orch.tts.confirm dur_ms=4787            ← the question, spoken
21:48:34  source=follow_up  pending_kind="pick_from"
          transcript="thanks for watching."  → follow_up_action="discard"
                                               follow_up="kept_listening"
21:48:42  listen_watchdog_fired — window abandoned
          /play/chosen count over the whole turn: 0
```

**Heard by the user: "did you mean The Archers, or The Archers Omnibus?"** —
which is the shortlist logic doing real work rather than reciting noise. The
daily programme and the Sunday omnibus are genuinely different things to want,
and before today one of them was picked silently.

What this single turn demonstrated end to end:

- **D6 is enforced.** A sound-alike reached the ranker, the ranker chose it, and
  the box asked instead of playing. Nothing played at any point.
- **The offered shortlist** put the pick first with a deduped alternative behind
  it, bounded so it stays answerable by ear (group 4's `MAX_OFFERED`).
- **The unrelated-reply path**, live: whisper hallucinated `"thanks for
  watching."` on near-silence — a well-known artefact on quiet audio — and it was
  correctly discarded while the window stayed open *without consuming the round*.
- **D2**, live: no answer came, the watchdog closed the window, nothing played.
- `below_min_plausible=true`, so this also exercised the documented path where a
  populated-but-implausible candidate set goes to the ranker rather than being
  refused outright.

**Gap this exposed — the offered set is not observable.** The logs carry
`pending_kind="pick_from"` but never the candidates that were offered. So from
Loki you can count confirmations but cannot ask the question that matters:
*were the options any good?* Given group 3 exists precisely to make this
measurable, that is a real omission — a confirmation offering two useful options
and one offering three near-identical ones are indistinguishable in the data.
Worth adding the offered ids/labels to the clarification log line before the
Loki measurement is used to judge whether the confirm layer earns its keep.

Still not demonstrated by voice: answering the question and having it play the
named programme. The follow-up capture picked up a whisper hallucination rather
than an answer, so the loop closed by timeout instead. It has automated coverage
(`answering_a_pick_from_plays_the_named_candidate_not_the_one_the_box_favoured`,
which deliberately answers with the *second* option so it cannot pass by playing
the pick).
