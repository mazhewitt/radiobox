## ADDED Requirements

### Requirement: On-demand resolution produces one verdict, and confirms the no-opinion paths

The orchestrator's on-demand path SHALL collapse to exactly one of three verdicts — `Confident(pick)`, `Ambiguous { pick, alternatives }`, or `Nothing` — and SHALL NOT play a candidate it has formed no positive opinion about.

- `Confident(pick)` SHALL play immediately. This is today's fast path and is untouched: a deterministic-clear hit, and the LLM ranker's pick at any score, are both `Confident`.
- `Ambiguous { pick, alternatives }` SHALL open a closed, candidate-backed `PickFrom` clarification over the shortlist already in hand at the decision point, and SHALL NOT play anything until the user answers.
- `Nothing` SHALL refuse as `unknown_entity`, exactly as today.

Confirmation SHALL fire on exactly two triggers, and on no others:

1. **No opinion was ever formed** — the LLM ranker call errored (timeout, connection refused, transport error) and at least one candidate cleared `MIN_PLAUSIBLE`. Logged as `confirm_trigger: "no_opinion"`, with `rank_path: "fallback_no_opinion"` (the rename of `fallback_deterministic`).
2. **The match was made by sound, not by tokens** — the candidate that would otherwise be played carries `phonetic: true`, on whichever path selected it. Logged as `confirm_trigger: "phonetic"`, leaving `rank_path` at whatever the selecting path produced.

The confirmation trigger SHALL be logged as its own attribute and SHALL NOT be expressed as a `rank_path` value. `rank_path` answers "how did ranking go?", and the two questions come apart: the phonetic trigger fires on turns where the ranker was demonstrably alive and picked (`rank_path: "llm_ranked"`). Collapsing them would silently move such a turn out of the `llm_ranked` bucket that the `log-aggregation` ranker-health alert counts as a success, changing that rule's denominator as a side effect of a change that has nothing to do with ranker health.

When both triggers apply to the same turn, `confirm_trigger` SHALL be `"no_opinion"`: it is the stronger statement, describing a turn in which nothing formed a judgement at all.

The `confirm_trigger` attribute's **presence is conditional on which branch produced the log event**, and a consumer cannot infer this from the value set alone:

- On an event recording a **selected candidate**, `confirm_trigger` SHALL always be present, taking the sentinel value `"none"` when neither trigger applies. It is emitted unconditionally rather than only on confirmed turns so that the event keeps a fixed field shape and the value set stays closed at `"no_opinion" | "phonetic" | "none"` — a query may therefore treat its absence on such an event as a defect, and MAY count `"none"` to obtain the unconfirmed-selection rate directly.
- On an event recording a **refusal reached without any confirmation having been offered** — an empty candidate list, an LLM decline, a malformed LLM response, or Ollama unreachable with nothing plausible — `confirm_trigger` SHALL NOT be present. Such a turn selected nothing, so there is no candidate whose selection could be confirmed, and emitting `"none"` there would assert a decision that was never reached. (A refusal caused by an *unanswered* confirmation is a different event and does carry the attribute — see "Low-confidence on-demand match is treated as not-found".)
- The `deterministic_clear` and `low_confidence` events SHALL NOT carry the attribute. Neither branch evaluates a confirmation trigger at all: the first is the fast path, which SHALL NOT confirm (see "The fast path never opens a window"), and the second selected nothing.

#### Scenario: The confirmation trigger is logged as its own attribute with a closed value set

- **WHEN** the orchestrator logs a selected candidate on the LLM branch
- **THEN** the event carries a `confirm_trigger` attribute whose value is one of `"no_opinion"`, `"phonetic"` or `"none"`
- **AND** no `confirm_trigger` value is also a `rank_path` value, so the two dimensions can be queried independently
- **AND** `rank_path` on that event is unchanged by the presence or value of `confirm_trigger` — in particular a confirmed LLM pick still logs `rank_path: "llm_ranked"`
- **WHEN** the orchestrator logs a refusal that was reached without offering a confirmation
- **THEN** the event carries no `confirm_trigger` attribute

The LLM ranker's pick SHALL NOT be subject to a score floor. The ranker is the best-judged component in this path: its prompt already refuses rather than picking the least-bad option, and flooring it would add a spoken round trip to turns that were going to be correct. There is deliberately no tunable band anywhere in this requirement — both triggers are categorical.

An unanswered clarification SHALL play nothing. Treating silence as tacit assent would be blind play with added latency, and would break the guarantee that a sound-alike never plays without a human saying yes. At most one confirmation SHALL be offered per turn.

#### Scenario: Ollama unreachable with a plausible candidate asks instead of playing

- **WHEN** the orchestrator's Ollama call errors
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT play any candidate on the strength of the deterministic score alone
- **AND** opens a `PickFrom` clarification over the plausible candidates, offering the highest-scoring one first
- **AND** logs `rank_path: "fallback_no_opinion"` with the Ollama failure reason

#### Scenario: A sound-alike is never played without a spoken yes

- **WHEN** the candidate the orchestrator would play carries `phonetic: true`
- **THEN** the orchestrator SHALL open a `PickFrom` clarification rather than proceed to playback
- **AND** this SHALL hold whichever path selected it, including a pick made by the LLM ranker
- **AND** logs `confirm_trigger: "phonetic"` alongside the `rank_path` the selecting path produced, which for an LLM pick remains `"llm_ranked"`

#### Scenario: The ranker's pick plays at any score

- **WHEN** the LLM ranker returns a valid in-range index and the chosen candidate does not carry `phonetic: true`
- **THEN** the verdict is `Confident` and the candidate plays with no confirmation
- **AND** no score floor is applied to the ranker's pick

#### Scenario: The confirmation is closed and candidate-backed

- **WHEN** the orchestrator opens a clarification for either trigger
- **THEN** the clarification's kind is `PickFrom` and its `candidates` list is non-empty
- **AND** each offered candidate carries the resolver candidate's `programme_id` as its id and its `title` as its label
- **AND** the skill outcome carries no `confirmation` alongside it (the documented mutual exclusion)

#### Scenario: An answer plays the named candidate and an out-of-set answer does not

- **WHEN** the user answers with one of the offered candidates
- **THEN** the orchestrator re-enters the originating skill on a new epoch and plays that candidate
- **WHEN** the reply resolves to an id that was not offered
- **THEN** it is discarded and nothing plays

#### Scenario: Silence plays nothing

- **WHEN** the clarification window closes on its deadline with no resolved reply
- **THEN** nothing plays
- **AND** the turn ends as an unfulfilled request, not as a played best guess

#### Scenario: The fast path never opens a window

- **WHEN** the resolution is a deterministic clear match or a resolver catalog short-circuit
- **THEN** no clarification is opened and playback starts on the existing fast path
- **AND** the added latency of this requirement on such a turn is zero
- **AND** a candidate carrying `phonetic: true` SHALL NOT be eligible for deterministic-clear selection at all, whatever its score and however the `HIGH_CONFIDENCE` threshold is configured — the fast path is the one arm that plays without evaluating a confirmation trigger, so the D6 guarantee that a sound-alike never auto-plays SHALL be enforced by the selection itself and not by two independently configured thresholds happening to agree

## MODIFIED Requirements

### Requirement: Tier ordering by content type

The resolver SHALL try tiers in order of simplicity for each content type. For on-demand audio, "simplest first" is implemented as a parallel Tier 1 + Tier 3 search whose merged candidate set feeds the orchestrator's on-demand ranker — with a short-circuit when Tier 1 alone produces a deterministic-clear hit.

#### Scenario: Live radio tier order uses URL-producing Tier 2 first

- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "..." }`
- **THEN** the resolver tries Tier 2 live-radio resolution first
- **AND** Tier 2 produces a deterministic streamable DASH manifest URL derived from the canonical BBC station ID
- **AND** the resolver falls back to Tier 3 browser-assisted resolution if Tier 2 cannot produce a usable URL (e.g. station not in deterministic list)

#### Scenario: On-demand audio runs Tier 1 and Tier 3 in parallel and merges candidates

- **WHEN** the resolver receives `POST /resolve { kind: "audio", name: "..." }`
- **THEN** the resolver matches the heard name against the in-memory YAML-warmed catalog (Tier 1 leg) and runs the Tier 3 ARIA browser search concurrently
- **AND** the Tier 1 leg consults pre-warmed cached entries — it does not perform a name→PID lookup followed by a request-time RSS fetch
- **AND** the resolver waits for both legs (subject to the deterministic-clear short-circuit below)
- **AND** merges results into a single candidate list of `[{ programme_id, title, href, score, phonetic }]`, deduped by `programme_id` and sorted by the canonical scorer
- **AND** when the same `programme_id` appears via both tiers, the Tier 1 candidate SHALL be the surviving entry
- **AND** each candidate carries a server-side tier annotation (`tier1` or `tier3`) that is NOT serialised into the orchestrator's ranker prompt
- **AND** does NOT use CSS selectors (e.g. `a[href*="/sounds/play/"]`) to pick a winner

#### Scenario: Deterministic-clear Tier 1 hit short-circuits Tier 3

- **WHEN** the resolver runs the merged on-demand path
- **AND** the Tier 1 leg returns exactly one cached candidate whose canonical score (see "Single canonical candidate scorer") against the heard query exceeds the `HIGH_CONFIDENCE` threshold by at least `MARGIN`
- **THEN** the resolver returns the single Tier 1 candidate without waiting for the Tier 3 leg
- **AND** logs `catalog_short_circuit: true` together with the chosen `programme_id`
- **AND** any in-flight Tier 3 work SHALL be cancelled or otherwise prevented from holding the response

#### Scenario: Chosen candidate plays via the carried tier with no post-hoc fallback

- **WHEN** the orchestrator selects a candidate from the merged list and asks the resolver to play it
- **AND** the chosen candidate carries `source: "tier1"`
- **THEN** the resolver plays the candidate via the Tier 1 RSS path (most recent enclosure, no MediaSelector)
- **AND** does NOT call MediaSelector for that candidate
- **WHEN** the chosen candidate carries `source: "tier3"`
- **THEN** the resolver extracts the VPID from the candidate's programme page and uses Tier 2 MediaSelector to obtain a playable stream URL
- **AND** the resolver does NOT silently re-attempt Tier 1 RSS if MediaSelector returns `selectionunavailable`

### Requirement: Fallback behaviour

The resolver SHALL distinguish between retriable and terminal failures and SHALL surface fallback decisions in its log line and in the structured `tried` field of any error response.

#### Scenario: Network/proxy failure triggers fallback

- **WHEN** a tier fails due to network error, browser unavailable, or geo-block
- **THEN** the resolver logs the failure reason
- **AND** attempts the next tier (or, for the on-demand merged path, treats one tier's failure as that tier returning zero candidates and continues with whatever the other tier produced)
- **AND** records the attempted-tier reason in the response's `tried` field if the request eventually fails

#### Scenario: Content not found does not trigger fallback

- **WHEN** a tier returns a definitive "not found" (HTTP 404, empty results, no matching station/programme)
- **AND** the content type matches the tier's capability
- **THEN** the resolver reports the content as not found (HTTP 404, `error.kind: "unknown_entity"`)
- **AND** does not fall back

#### Scenario: Low-confidence on-demand match is treated as not-found

- **WHEN** the orchestrator's on-demand candidate ranking, applied to the merged Tier 1 + Tier 3 candidate list, yields no playable choice — specifically the candidate list is empty, OR the LLM ranking returns `{ "index": null }` or a malformed/out-of-range response, OR (when Ollama is unreachable) no candidate scores above `MIN_PLAUSIBLE`, OR a confirmation was offered and the window closed without a resolved answer
- **THEN** the orchestrator surfaces the result as HTTP 404 with `error.kind: "unknown_entity"`
- **AND** does NOT play any candidate as a "best guess"
- **AND** the deterministic token-overlap score alone SHALL NOT cause this outcome for a non-empty candidate set: a populated set in which nothing clears `MIN_PLAUSIBLE` is sent to the LLM ranker, not refused outright
- **AND** the rank decision appears in orchestrator logs as one of `rank_path: "low_confidence"` (empty list), `"llm_none"` (LLM returned null), `"llm_invalid"` (malformed/out-of-range LLM response), `"fallback_low_confidence"` (Ollama unreachable with nothing plausible), or `"fallback_no_opinion"` (Ollama unreachable with something plausible — the rename of `"fallback_deterministic"`, which SHALL NOT appear)
- **AND** a refusal caused by an unanswered confirmation keeps the `rank_path` of the path that selected the candidate — so an unanswered phonetic confirmation on an LLM pick still reads `rank_path: "llm_ranked"` — and is distinguished by its `confirm_trigger` attribute, because the ranker's health is not what failed on that turn

#### Scenario: All tiers exhausted

- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason

### Requirement: On-demand candidate extraction and ranking

The on-demand path SHALL extract candidates from the merged Tier 1 (curated-catalog RSS lookup) and Tier 3 (BBC Sounds search ARIA snapshot) sources, and the orchestrator SHALL rank candidates against the heard query before any VPID resolution. The resolver MUST NOT trust the first audio result on the search page as authoritative when more than one candidate exists, and the curated catalog SHALL function as a fast-path optimisation rather than a hard membership gate.

For Tier 3 on-demand **episode** results (`/sounds/play/…`, `/sounds/series/…`), the resolver SHALL populate each candidate's `title` with the episode-distinguishing text — the programme brand together with its season/sub-series and episode title — derived from the search result's child text nodes, NOT the programme brand name alone. Brand-level results (`/sounds/brand/…`) MAY carry the brand title alone. The candidate list shape is `[{ programme_id, title, href, score, phonetic }]`; the `title` content is episode-aware and `score` is the canonical scorer's value for the candidate against the heard query.

`phonetic` is a boolean the resolver SHALL set on **every** candidate the merged path returns, never leaving it absent. It is `true` exactly when the candidate was contributed by a phonetic (Double Metaphone) pass rather than by token overlap, on either lookup leg, and `false` otherwise. It records *how the match was made*, not which index it came from, and it is the only thing that lets a downstream consumer distinguish a sound-alike from a real title match. It SHALL NOT be serialised into the orchestrator's ranker prompt. The orchestrator SHALL treat an absent `phonetic` field as `false`, so that a resolver deployed without it degrades to today's behaviour rather than confirming on everything.

Ranking is performed by the orchestrator (root netns, Rust) so the LLM call does not cross the `bbc` netns boundary. The resolver MUST NOT call Ollama. The resolver returns a typed candidate list `[{ programme_id, title, href, score, phonetic }]`; the orchestrator applies its thresholds (`HIGH_CONFIDENCE`, `MIN_PLAUSIBLE`, `MARGIN` — current semantics and env overrides unchanged) to the resolver-provided scores, chooses one candidate (or none, or a set to confirm), and asks the resolver to play the chosen candidate. The orchestrator SHALL NOT recompute deterministic scores. The candidate's tier annotation flows through to playback (see "Tier ordering by content type").

The resolver-provided deterministic score SHALL NOT, on its own, cause a non-empty candidate set to be refused. The `MIN_PLAUSIBLE` threshold acts as a fast-path/subset signal, not a hard gate: when no candidate is a deterministic clear match, the orchestrator SHALL consult the LLM ranker over the candidates. The orchestrator SHALL refuse the resolution (`unknown_entity`) only when the candidate list is empty, or when the LLM returns no confident match, or (when the LLM is unreachable) when no candidate reaches `MIN_PLAUSIBLE`, or when a confirmation it offered went unanswered.

#### Scenario: Episode results carry episode-aware titles

- **WHEN** the resolver parses a Tier 3 BBC Sounds search result for an on-demand episode whose page exposes a brand plus season and episode title (e.g. brand "Politically", season "Ten Years After Brexit", episode "1. The Economy")
- **THEN** the resulting candidate's `title` SHALL include the season and episode text (e.g. "Politically — Ten Years After Brexit — 1. The Economy"), not "Politically" alone
- **AND** the candidate's `programme_id` and `href` (`/sounds/play/…`) SHALL be unchanged

#### Scenario: Deterministic clear match is selected without LLM

- **WHEN** the orchestrator receives a voice/MCP on-demand request and the resolver returns N candidates from the merged path
- **AND** exactly one candidate's resolver-provided score is above `HIGH_CONFIDENCE`
- **AND** that candidate's score exceeds the next-best by at least `MARGIN`
- **THEN** the orchestrator selects that candidate without invoking Ollama
- **AND** logs `rank_path: "deterministic_clear"` with the chosen `programme_id`, `title`, and score

#### Scenario: Ambiguous query is resolved by LLM ranking over the merged list

- **WHEN** the orchestrator receives a non-empty candidate set from the merged path and no single candidate is a deterministic clear match
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator sends a single constrained ranking prompt over the plausible candidates to the configured Ollama model (`gemma4:e4b-nvfp4` by default)
- **AND** the prompt asks the model to return `{ "index": <int> | null, "reason": <string> }` over the candidate set
- **AND** the prompt does NOT expose the per-candidate tier annotation or the `phonetic` flag to the model
- **AND** if the response is a valid in-range index, the orchestrator selects that candidate
- **AND** logs `rank_path: "llm_ranked"` with the chosen index and the model's `reason`

#### Scenario: Non-empty set below the plausibility floor still reaches the LLM

- **WHEN** the orchestrator receives a non-empty candidate set and no candidate's resolver-provided score reaches `MIN_PLAUSIBLE` (e.g. the heard query is an episode title but every candidate title scored low)
- **THEN** the orchestrator SHALL send the full candidate set to the LLM ranker rather than refusing outright
- **AND** logs `rank_path: "llm_ranked"` with an attribute indicating the plausibility floor was not met (e.g. `below_min_plausible: true`)
- **AND** if the LLM returns a valid in-range index, the orchestrator selects that candidate and proceeds to playback

#### Scenario: LLM returns "no confident match"

- **WHEN** the LLM ranking call returns `{ "index": null }` (or a malformed response, or an out-of-range index)
- **THEN** the orchestrator treats the resolution as `unknown_entity`
- **AND** does NOT proceed to playback
- **AND** logs `rank_path: "llm_none"` (or `"llm_invalid"` for malformed responses)

#### Scenario: Empty candidate list is refused as low confidence

- **WHEN** the merged path returns zero candidates for the query
- **THEN** the orchestrator treats the resolution as `unknown_entity` without invoking Ollama
- **AND** logs `rank_path: "low_confidence"`
- **AND** `rank_path: "low_confidence"` SHALL be reserved for the empty-list case so it is distinguishable from a populated set that the LLM declined

#### Scenario: Ollama unreachable does not fall back to a deterministic first-pick

- **WHEN** the orchestrator's Ollama call errors (timeout, connection refused, transport error)
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT select the highest-scoring candidate and proceed to playback as if the deterministic match had been clear
- **AND** the resolution is `Ambiguous` and confirmation is sought (see "On-demand resolution produces one verdict, and confirms the no-opinion paths")
- **AND** logs `rank_path: "fallback_no_opinion"` with the Ollama failure reason, replacing the former `"fallback_deterministic"` label

#### Scenario: Ollama unreachable with nothing plausible is refused

- **WHEN** the orchestrator's Ollama call errors
- **AND** no candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT blind-play a candidate
- **AND** treats the resolution as `unknown_entity`
- **AND** logs `rank_path: "fallback_low_confidence"` with the Ollama failure reason

#### Scenario: A candidate echoed back to the resolver is accepted whole

- **WHEN** the orchestrator posts a chosen candidate to `POST /resolve/chosen` or `POST /play/chosen`
- **THEN** the resolver SHALL accept the full candidate object, including the `phonetic` field, without rejecting it as an unknown property
- **AND** the resolver SHALL ignore `phonetic` when resolving or playing — it is an orchestrator-side decision input only

### Requirement: A supplementary programmes index sourced from the /programmes A–Z player slice

The resolver SHALL maintain a second in-memory catalogue index, built from the BBC `/programmes` A–Z **player** slice (`GET /programmes/a-z/by/<letter>/player.json?page=N`), which enumerates what is currently available to play and adds a measured 4,349 net-new entries.

It exists because the BBC podcast directory covers podcastable shows only and
omits titles that have no RSS feed — measured 2026-07-28, `Today`, `PM`, `The
World at One`, `The World This Weekend` and `BBC News` are all absent from its
1,004 entries.

This index is NOT a second Tier 1 source. "Tier 1" in this system names a
playback path, not a lookup: a candidate carrying `source: "tier1"` is played by
parsing its RSS feed and these entries have no feed. Every candidate produced
from this index SHALL therefore carry `source: "tier3"` and play by resolving
the brand PID to a child episode VPID through the `/programmes` JSON API, then
playing that VPID via Tier 2 MediaSelector. Such a candidate SHALL NOT count towards
`tier1_count` and SHALL NOT be eligible for the deterministic-clear Tier 1
short-circuit, whose contract is that the chosen candidate plays via RSS.

The index reflects **current availability and is not a stable membership
oracle**. The player slice is a churn index with holes — re-measured 2026-07-28
over a complete 523-page crawl, `The News Quiz` is absent from it while
remaining a BBC programme. (`The World at One` was recorded as absent on
2026-07-27; that reading was wrong. It is present as `World at One`,
`b006qptc` — the earlier probe compared exact title strings and the index
carries canonical `/programmes` titles, which often drop a leading article.
Any elimination decision consulting this index must therefore match titles the
way the resolver's scorer does, not by string equality.) A miss SHALL
therefore be treated as evidence that a title is not
currently available on the BBC, never as proof that it does not exist there; any
elimination decision that leans on this index SHALL state that distinction where
it is configured.

The index SHALL contain only programmes whose `ownership.service.type` is
`radio` and whose `programme.type` is `brand` or `series`. Bare episodes SHALL be
excluded: they compete with their own parent inside the high-confidence band, and
a confident wrong match on the play path *plays* the wrong thing.

Each entry's title SHALL be taken from the nested `programme.title`, which the
source already supplies un-inverted, and NOT from the outer A–Z display title,
which is inverted (`"Pact, The"`).

The index SHALL be keyed by programme PID, so that a PID appearing under more
than one letter yields exactly one entry (measured: 878 of 6,143 rows).

Each entry SHALL carry its kind (`brand` or `series`) and its first-broadcast
date, so that a title matching more than one PID can be resolved deterministically
in favour of a `brand` over a `series`, and below that in favour of the more
recent first-broadcast date. An entry missing a PID or a title SHALL be skipped
rather than fail the build, and the skip count SHALL be logged.

This index's lookup leg MAY contribute at most one phonetic assist per query,
under the same Double Metaphone distance and minimum-code-length rules as the
directory catalog's. A candidate contributed by that phonetic pass SHALL carry
`phonetic: true`, exactly as the directory catalog's does. The flag records how
the match was made, not which index produced it, and this corpus is roughly five
times the directory's — so if the flag were set on only one leg, the larger
collision surface would be the unprotected one.

This index SHALL be kept separate from the podcast directory catalog and SHALL
NOT be merged into it. Membership of the directory catalog is itself the claim
that an RSS feed exists; these entries have none, and the two sets are
complementary rather than nested (measured: 100 directory entries are absent from
the player slice). A candidate produced from this index SHALL carry the href
shape the brand→episode resolver matches, `/sounds/brand/<pid>`, for **both**
kinds: that resolver works from the PID against the `/programmes` API and never
inspects the href, and a `series` entry resolves through it exactly as a `brand`
does.

#### Scenario: An index match is a Tier 3 candidate, not a Tier 1 one

- **WHEN** a heard query matches an entry in this index and not the podcast directory
- **THEN** the emitted candidate carries `source: "tier3"` and the href `/sounds/brand/<pid>`
- **AND** it is excluded from `tier1_count` and from the deterministic-clear Tier 1 short-circuit
- **AND** it plays via brand→episode resolution followed by Tier 2 MediaSelector, never via RSS

#### Scenario: Radio brands and series are indexed, everything else is dropped

- **WHEN** the resolver builds the index from an A–Z player page containing radio brands, radio series, radio episodes, television entries and entries with no ownership service
- **THEN** the resulting index contains exactly the radio brands and radio series
- **AND** contains no episode, no television entry, and no entry whose ownership service type is absent or null

#### Scenario: Titles come from the nested programme, already un-inverted

- **WHEN** an A–Z entry carries the display title `"Pact, The"` and a nested `programme.title` of `"The Pact"`
- **THEN** the index entry's title is `"The Pact"`
- **AND** no un-inversion transform is applied to it

#### Scenario: A PID listed under several letters yields one entry

- **WHEN** the same programme PID appears in more than one letter's pages
- **THEN** the index contains exactly one entry for that PID

#### Scenario: A title matching several PIDs resolves by kind then recency

- **WHEN** two index entries share a title
- **AND** one is a `brand` and the other a `series`
- **THEN** the `brand` is preferred
- **WHEN** two entries share a title and are the same kind
- **THEN** the one with the more recent first-broadcast date is preferred

#### Scenario: Malformed entries are skipped, not fatal

- **WHEN** an A–Z page contains an entry with no programme PID or no title
- **THEN** that entry is excluded from the index
- **AND** the count of skipped entries is logged
- **AND** every well-formed entry on the page is indexed normally

#### Scenario: An index-sourced phonetic hit is flagged as phonetic

- **WHEN** the index leg's token pass finds no `HIGH_CONFIDENCE` winner and its phonetic pass contributes an entry
- **THEN** that candidate carries `phonetic: true`
- **AND** the index leg's token-matched candidate in the same result carries `phonetic: false`
