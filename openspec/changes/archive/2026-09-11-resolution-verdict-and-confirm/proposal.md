# One resolution verdict, and confirmation on the two no-opinion paths

## Why

Two places in the BBC on-demand path play a candidate the system has **no positive
opinion about**. Neither is a tuning question — in both cases the code has already
concluded it does not know, and then plays something anyway.

1. **`fallback_deterministic` blind-plays `subset[0]`.** When Ollama is unreachable,
   `classify_llm_outcome` (`on_demand.rs:44`) plays the top-scoring candidate as long as
   *something* cleared `MIN_PLAUSIBLE` (0.4) — so a 0.41 candidate plays exactly like a
   1.0 one. This is the path that served *Farming Today* for "the today programme" for a
   month, and it accounts for most of the wrong serves in the programme's prod evidence
   table — including several "correct" ones that were pure luck (index 0 happening to be
   right).
2. **Phonetic hits can auto-play, contradicting design D6.**
   `archive/2026-07-07-catalog-from-podcast-directory` D6 promised Double Metaphone
   matches would never auto-play. The structural half is real — the phonetic pass only
   runs when nothing reached `HIGH_CONFIDENCE` by token overlap, so it can never win the
   catalog short-circuit — but once a phonetic hit joins the merged list it is
   indistinguishable from a token match: there is no `phonetic` flag on the candidate DTO,
   so nothing downstream can tell it apart. It auto-plays whenever the LLM ranker picks
   it, or whenever Ollama is down and it happens to be top-scoring. D6's own audit found
   **14.3%** of the eligible directory has at least one distance-≤1 collision to a
   differently-titled show, so this is not theoretical.

The third branch that would fix both — *ask* — does not exist. Every arm of the
`RankDecision` match produces a played candidate or an early `Err(UnknownEntity)`.

**The machinery to ask is already built and has zero callers.** `ClarificationKind::
{WhichStation, WhichProgramme, PickFrom}` are documented as closed and candidate-backed
(`radiobox-voice/src/skill.rs:96-105`); `Clarification` carries `candidates`
(`skill.rs:141-158`); the decider builds a closed prompt, parses `answer:<id>` and
validates the id against the offered set (`follow_up.rs:191-202`, `:350-351`);
`RunAnswer` re-enters the originating skill on a new epoch
(`http/listen/follow_up.rs:145-192`); round-capping, window deadline, epoch supersession
and duck/restore are all handled. A grep for production constructors of any *closed* kind
returns nothing — the only clarifications ever built are the *open* `RepeatThat` ones.
**The road is paved and empty.** This slice is mostly wiring, not building.

Promoted from `.scratch/search-improvements/03-never-blind-play.md` and
`.scratch/search-improvements/05-resolution-verdict-and-confirm.md`. **They are promoted
as ONE change** — 03's two paths are 05's only confirm triggers, so splitting them opens a
window where an Ollama outage takes on-demand search dark for no benefit.

Promotion, rather than a direct fix, is forced by a head-on spec conflict.
`content-resolution`'s shipped scenario *"Ollama unreachable falls back to deterministic
first-pick"* **mandates the exact behaviour this change removes**: "selects the candidate
with the highest resolver-provided score / proceeds to playback as if the deterministic
match had been clear". That cannot be changed by editing code; it needs a MODIFIED delta.

## What Changes

- **A `phonetic: boolean` flag on the resolver's candidate DTO**, set by the phonetic
  branch of *both* lookup legs (the directory catalog and the supplementary programmes
  index), mirrored on the orchestrator's `Candidate` with a `false` default. Inert on its
  own; it is the carrier for trigger 2.
- **A provider-neutral resolution verdict** — `Confident(pick)` / `Ambiguous { pick,
  alternatives }` / `Nothing` — replacing the private play-or-fail collapse. Small type,
  but it is what makes "ask when unsure" one behaviour instead of three.
- **The two no-opinion paths route to `Ambiguous`** instead of to a play: Ollama
  unreachable with a plausible candidate (`rank_path: "fallback_no_opinion"`, a *rename* of
  `fallback_deterministic`), and any chosen candidate carrying `phonetic: true`. The
  confirmation trigger is logged as its own `confirm_trigger` attribute rather than as a
  `rank_path` value — see "Why the confirm trigger is not a `rank_path`" below.
- **The first production `PickFrom`**, built from the shortlist already in hand at the
  decision point (`on_demand.rs:146` materialises `subset` — ordered, scored, deduped;
  `programme_id` → `id`, `title` → `label`). `dispatch_audio` plumbs `follow_up` back up,
  where it returns `None` on both arms today.

### Decisions carried in from the issues (settled 2026-07-26, not re-opened here)

- **D1 — Trust the ranker.** Its pick always plays, whatever it scores. Confirmation fires
  on exactly the two no-opinion triggers above. The ranker's prompt already refuses rather
  than picking the least-bad option, and run against the real prod misses it got them
  right. Flooring it would second-guess the one component in this path with good judgement
  and add round-trips to turns that were going to be correct. **The contingency on
  `01-verify-ranker-live-in-prod` is discharged** — the stage-0 gate passed 2026-07-27
  with the first `rank_path="llm_ranked"` ever observed in prod.
- **D2 — Silence refuses.** The window closes and nothing plays. Because D1 confines
  confirmation to no-opinion paths, treating silence as tacit yes would be blind-play with
  added latency and would break the guarantee that a sound-alike never plays without a
  human saying yes.
- **D3 — Dissolved by D1.** Both triggers are categorical (Ollama is up or down; a
  candidate is phonetic or it is not), so there is no band width left to tune. One confirm
  max per turn, already enforced by `rounds_used`.
- **Spotify is out of scope.** `SearchOutcome` is `Pick | Empty` and it plays index 0 —
  Spotify currently cannot express uncertainty at all, so there is nothing to trigger on.
  That is `.scratch/search-improvements/04-spotify-match-confidence`.

### The interim refusal in issue 03 is not shipping — the task slicing removes it

Issue 03 proposed refusing on both paths until 05 landed, and flagged the sequencing
risk itself: refusing `fallback_deterministic` makes an Ollama outage read as silence.
The task groups below avoid that window entirely rather than shortening it. Groups 1–3
are all **behaviour-preserving**: group 1 is an inert DTO field, group 2 introduces the
verdict as a pure refactor, and group 3 routes the two paths to `Ambiguous` and relabels
the logs while `Ambiguous` still plays its `pick`. Behaviour changes only in group 4,
where the dialogue arrives in the same step that stops the blind play. So there is never
a deployed state that refuses without being able to ask.

Group 3 is also the measurement this programme has not had: it makes both trigger rates
visible in Loki *before* any user-facing change depends on them.

### Which turns get *worse* — the deliberate regression

This is not a strict improvement everywhere, and it should not be read as one. Because the
phonetic trigger fires on whichever path selected the candidate, it also fires when the
**LLM ranker picked a phonetic candidate and picked it correctly**. Those turns auto-play
today and will, from group 4, cost a spoken confirmation of roughly 2 s instead. A user who
says "moral less" and gets *More or Less* immediately today will be asked first.

That is accepted, on two grounds. D6's audit measured **14.3%** of the eligible directory
carrying at least one distance-≤1 phonetic collision to a differently-titled show, so the
population of phonetic hits contains a real and measurable share of wrong ones, and there
is no signal available at that point to tell a correct sound-alike from an incorrect one —
that is precisely what "matched by sound" means. And the programme's own budgeting argument
applies: a ~2 s confirm replaces a stop, a rephrase and a retry, so **the dialogue is paid
for out of the wrong-answer budget, not the right-answer budget**. The confirm is bounded
at one per turn and never fires on the fast paths (`deterministic_clear`, catalog
short-circuit), which are the overwhelming majority of correct turns.

Group 3 exists partly to size this before group 4 makes it user-visible: it logs the
trigger without acting on it, so the rate of "phonetic confirm on an `llm_ranked` turn" is
measurable in Loki first. If that rate turns out to be high, restricting trigger 2 to
non-`llm_ranked` paths is a one-line change and a D1 re-reading — but it should be decided
on data, not in advance.

### Why the confirm trigger is not a `rank_path`

Making `phonetic_confirm` a `rank_path` value was the obvious first design and it is wrong,
because `rank_path` is not free — `log-aggregation`'s "Persistent on-demand ranker failure
raises a provisioned alert" computes a ratio over exactly five of its values
(`fallback_no_opinion`, `fallback_low_confidence`, `llm_invalid` against
`llm_ranked`, `llm_none`).

The phonetic trigger can fire on a turn where `rank_path` is `llm_ranked`: the ranker was
reached, answered, and picked. Relabelling that turn would remove an LLM-branch **success**
from the alert's denominator and add it to neither side — biasing a ranker-health rule
toward firing under exactly the traffic that proves the ranker healthy, as a side effect of
a change with nothing to do with ranker health. So `rank_path` keeps answering "how did
ranking go?" and gains no new member, and the confirmation trigger becomes an orthogonal
`confirm_trigger` attribute the alert does not read.

`fallback_deterministic` → `fallback_no_opinion` is by contrast a pure **rename**: same
condition (Ollama errored with something plausible), same membership of the failure set,
same cardinality. Only the orchestrator's response changed, which a rule measuring ranker
health cannot observe. The old name described the remedy rather than the fault, and the
remedy is what this change deletes.

## Capabilities

### Modified Capabilities

- `content-resolution`: the candidate DTO gains `phonetic`; the Ollama-unreachable
  fallback stops blind-playing and confirms instead; the `rank_path` enumeration gains
  `fallback_no_opinion` and `phonetic_confirm`; the supplementary programmes index's
  phonetic assist is required to flag itself. A new requirement states the verdict and the
  two confirm triggers.
- `podcasts`: the directory catalog's phonetic pass is required to *mark* its candidate,
  not merely to score it below `HIGH_CONFIDENCE`. See the decision note below.
- `log-aggregation`: the ranker-failure alert's failure set names `fallback_deterministic`
  **in SHALL text**, so the group-3 rename makes that shipped requirement false unless it
  is modified here. The delta renames the label, states that it is a rename rather than a
  new member, and pins the membership of both sides of the ratio so the confirm trigger
  cannot leak into it later.

### Capabilities deliberately NOT modified

- `speech-understanding`: its "Follow-up utterances are understood as a command first,
  then in context" requirement already defines the answer space of a **closed** prompt as
  "its offered candidates and the fragments they disambiguate" — which is exactly what a
  `PickFrom` is. Nothing in it, or in `continued-conversation`, constrains *who* may
  construct a closed clarification; `continued-conversation` says only that a window
  "SHALL be opened only when the originating skill explicitly requests one", and the BBC
  skill is such a skill. So the first production `PickFrom` is a new *caller* of an
  already-specified surface, not a change to it. No delta.
- `continued-conversation`: D2 (silence refuses) is already its shipped behaviour — the
  window "closes on a resolved reply, on deadline expiry, or on a superseding wake", and
  expiry plays nothing. Restating it here would duplicate, not modify.

### Decision: `podcasts` gets a MODIFIED delta, not "purely additive"

Arguable both ways, and the additive reading is not silly. `podcasts`' "Podcast name
resolution" requirement constrains *scoring and short-circuit* behaviour — "a phonetic-only
match SHALL score below `HIGH_CONFIDENCE` and SHALL NOT short-circuit Tier 3" — and both
remain literally true after this change. The flag is a field on a DTO that
`content-resolution` owns, so one could argue the whole delta belongs there.

Modified, deliberately. The reason is that the flag is a **promise carrier**, not an
incidental field. The confirm behaviour specified in `content-resolution` is only
meaningful if the *producer* is required to set the flag, and the producer is this
capability's Tier 1 leg. Leave it additive and the D6 guarantee has no requirement behind
it on the producing side: the phonetic pass could quietly stop marking its candidate, every
sentence of every shipped requirement would still hold, and sound-alikes would auto-play
again. That is precisely the failure this change exists to fix — D6 was a *design* promise
that never became a *spec* requirement, and went unenforced for a month. One sentence and
one scenario in the producing capability is the cheapest way to stop that recurring.

## Impact

- **Phase**: Phase 2. **Tiers**: unchanged. **Targets**: dev VM for `make test-all`; Mac
  Studio orchestrator + resolver, then the Pi, in prod.
- Code: `resolver/src/mergedSearch.ts`, `resolver/src/resolver/vpidExtraction.ts`,
  `resolver/src/{resolveRoute,playRoute}.ts`,
  `crates/radiobox-orchestrator/src/{ranking.rs,on_demand.rs}`,
  `crates/radiobox-orchestrator/src/skills/bbc.rs`.
- **Deploy ordering — group 1 is safe in both directions, but only because it is also
  applied to the echo-back leg.** The orchestrator does not merely *read* candidates; it
  serialises the whole `Candidate` back to the resolver on `/resolve/chosen` and
  `/play/chosen` (`resolve/candidates.rs` — `.json(candidate)`), and **both of those
  Fastify body schemas set `additionalProperties: false`**. So an unguarded new field
  would be rejected 400 by an old resolver, failing every ranked on-demand turn during a
  mixed deploy. That is why `score` is explicitly listed in those schemas today with the
  comment "the orchestrator echoes the whole candidate back, so accept (and ignore) it
  here". Group 1 does the same for `phonetic` **and** additionally skips serialising it
  when false, so the flag only ever appears on the wire for the small minority of
  candidates that are phonetic. Directions covered:
  - new orchestrator ← old resolver (no field): `#[serde(default)]` reads `false`;
  - old orchestrator ← new resolver (extra field): serde ignores unknown fields by
    default and `deny_unknown_fields` appears nowhere in `crates/` — verified;
  - new orchestrator → old resolver (echo-back): the field is omitted entirely unless
    true, and the resolver schemas accept it from this change onward.
- Out of scope: Spotify confirmation (`04-spotify-match-confidence`), a candidate-id
  carrying answer re-entry (today's `RunAnswer` re-enters by label, costing a second
  scoped-LLM call and resolver round trip — acceptable for a first cut), and the
  `kind`-level misroute in `11-bbc-intent-live-radio-misfire`, which the verdict layer
  structurally cannot catch.
- **A third deploy target, easy to miss**: group 3's rename lands in the NAS log stack
  (`deploy/nas/loki-grafana/` — alerting YAML, dashboard JSON, and a fire-drill fixture in
  its README), which redeploys on its own path, not with the Pi or the Mac Studio. Landing
  the code rename without redeploying that stack leaves the alert matching a label nothing
  emits — i.e. permanently silent, which reads identically to "healthy".

## Archive ordering — three open changes now overlap

There are currently **three** unarchived changes carrying deltas that touch each other, and
this one overlaps both of the others:

| Change | Capability → Requirement | Relationship to this change |
|---|---|---|
| `provider-routing-index-probe` | `podcasts` → "Podcast name resolution" | this change's `podcasts` delta is written **on top of** its text (the `^[bmp][0-9a-z]{7}$` PID regex, the not-in-catalog-PID paragraph) |
| `ranker-liveness-probe` | `log-aggregation` → "Persistent on-demand ranker failure raises a provisioned alert" | this change's `log-aggregation` delta is written **on top of** its text (the traffic-dependence paragraph and the "quiet window" scenario) |
| this change | both of the above, plus `content-resolution` | strict superset of both overlaps |

**Proposed rule, and it is stronger than "whoever archives second re-checks": this change
archives LAST, after both of the others.** The reason it works is that the overlap is not
symmetric. Both other changes' texts are already *contained* in this change's deltas, so
archiving this one last is guaranteed to be correct with no re-checking at all. Archiving
it earlier is guaranteed to be *wrong* in a specific, silent way: `provider-routing-index-probe`
would then re-assert a "Podcast name resolution" that has lost the `phonetic` marking
requirement, and `ranker-liveness-probe` would re-assert an alert requirement whose failure
set still names the retired `fallback_deterministic` — in both cases reinstating exactly the
unenforced-promise shape this change exists to remove, and passing `--strict` while doing
it, because the validator checks structure and not intent.

This rule is recorded in all three proposals so it survives whichever one a future agent
picks up first. It costs nothing: neither of the other two is blocked by this change's
implementation, and this change has four task groups still to land, so it will be last
anyway on the current plan. If that stops being true — if either of the others stalls —
the fallback is to lift the overlapping requirement text into whichever change archives
first and re-derive this change's delta from the synced spec, which is the manual work the
ordering rule exists to avoid.
