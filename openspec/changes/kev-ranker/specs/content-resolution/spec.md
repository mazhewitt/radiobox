## MODIFIED Requirements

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

- **WHEN** the orchestrator's on-demand candidate ranking, applied to the merged Tier 1 + Tier 3 candidate list, yields no playable choice — specifically the candidate list is empty, OR the ranker's top choice is `none`, OR the ranker's top choice is a title whose probability is below the ask threshold, OR the ranker's reply is malformed or names an option that was not offered, OR (when the ranker is unreachable) no candidate scores above `MIN_PLAUSIBLE`, OR the ranker's top choice is in the ask band and the turn cannot open a follow-up window
- **THEN** the orchestrator surfaces the result as HTTP 404 with `error.kind: "unknown_entity"`
- **AND** does NOT play any candidate as a "best guess"
- **AND** the deterministic token-overlap score alone SHALL NOT cause this outcome for a non-empty candidate set: a populated set in which nothing clears `MIN_PLAUSIBLE` is sent to the ranker, not refused outright
- **AND** the rank decision appears in orchestrator logs as one of `rank_path: "low_confidence"` (empty list), `"llm_none"` (the ranker chose `none`, or chose a title below the ask threshold), `"llm_invalid"` (malformed reply or an option that was not offered), `"fallback_low_confidence"` (ranker unreachable with nothing plausible), `"fallback_no_opinion"` (ranker unreachable with something plausible — the rename of `"fallback_deterministic"`, which SHALL NOT appear), or `"llm_ranked"` with `confirm_trigger: "unsure"` (a ranker pick in the ask band, refused because the turn cannot open a follow-up window)
- **AND** an offered confirmation is not a refusal: the turn that offers it answers HTTP 200 with the follow-up window open, and its rank line keeps the `rank_path` of the path that selected the candidate — so a phonetic or an unsure confirmation on a ranker pick still reads `rank_path: "llm_ranked"` — and is distinguished by its `confirm_trigger` attribute, because the ranker's health is not what is in question on that turn. When the window closes unanswered nothing is played and no further response or rank line is produced; a reply arriving after expiry is handled as an ordinary utterance, because the window is gone; HTTP 200 with `follow_up: "expired"` is returned only when the window expires while a reply to it is being resolved

#### Scenario: All tiers exhausted

- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason

### Requirement: On-demand candidate extraction and ranking

The on-demand path SHALL extract candidates from the merged Tier 1 (curated-catalog RSS lookup) and Tier 3 (BBC Sounds search ARIA snapshot) sources, and the orchestrator SHALL rank candidates against the heard query before any VPID resolution. The resolver MUST NOT trust the first audio result on the search page as authoritative when more than one candidate exists, and the curated catalog SHALL function as a fast-path optimisation rather than a hard membership gate.

For Tier 3 on-demand **episode** results (`/sounds/play/…`, `/sounds/series/…`), the resolver SHALL populate each candidate's `title` with the episode-distinguishing text — the programme brand together with its season/sub-series and episode title — derived from the search result's child text nodes, NOT the programme brand name alone. Brand-level results (`/sounds/brand/…`) MAY carry the brand title alone. The candidate list shape is `[{ programme_id, title, href, score, phonetic }]`; the `title` content is episode-aware and `score` is the canonical scorer's value for the candidate against the heard query.

`phonetic` is a boolean the resolver SHALL set on **every** candidate the merged path returns, never leaving it absent. It is `true` exactly when the candidate was contributed by a phonetic (Double Metaphone) pass rather than by token overlap, on either lookup leg, and `false` otherwise. It records *how the match was made*, not which index it came from, and it is the only thing that lets a downstream consumer distinguish a sound-alike from a real title match. It SHALL NOT be serialised into the orchestrator's ranker request. The orchestrator SHALL treat an absent `phonetic` field as `false`, so that a resolver deployed without it degrades to today's behaviour rather than confirming on everything.

Ranking is performed by the orchestrator (root netns, Rust) so the ranker call does not cross the `bbc` netns boundary. The resolver MUST NOT call the ranker or Ollama. The resolver returns a typed candidate list `[{ programme_id, title, href, score, phonetic }]`; the orchestrator applies its thresholds (`HIGH_CONFIDENCE`, `MIN_PLAUSIBLE`, `MARGIN` — current semantics and env overrides unchanged) to the resolver-provided scores, chooses one candidate (or none, or a set to confirm), and asks the resolver to play the chosen candidate. The orchestrator SHALL NOT recompute deterministic scores. The candidate's tier annotation flows through to playback (see "Tier ordering by content type").

The ranker is the Kev decision model served on the LAN. The orchestrator asks it one multiple-choice question whose options are the candidate titles, in the order the ranker was given them, followed by a `none` option meaning that no listed title matches. Kev returns its top choice and a probability for each option; the probability of the top choice is the ranker's confidence. The orchestrator SHALL NOT fall back to any other model when Kev cannot be reached or fails.

The resolver-provided deterministic score SHALL NOT, on its own, cause a non-empty candidate set to be refused. The `MIN_PLAUSIBLE` threshold acts as a fast-path/subset signal, not a hard gate: when no candidate is a deterministic clear match, the orchestrator SHALL consult the ranker over the candidates. The orchestrator SHALL refuse the resolution (`unknown_entity`) only when the candidate list is empty, or when the ranker's top choice is `none` or a title below the ask threshold, or when the ranker's reply is malformed, or (when the ranker is unreachable) when no candidate reaches `MIN_PLAUSIBLE`, or when the turn needs to ask and cannot open a follow-up window, or when a confirmation it offered went unanswered.

#### Scenario: Episode results carry episode-aware titles

- **WHEN** the resolver parses a Tier 3 BBC Sounds search result for an on-demand episode whose page exposes a brand plus season and episode title (e.g. brand "Politically", season "Ten Years After Brexit", episode "1. The Economy")
- **THEN** the resulting candidate's `title` SHALL include the season and episode text (e.g. "Politically — Ten Years After Brexit — 1. The Economy"), not "Politically" alone
- **AND** the candidate's `programme_id` and `href` (`/sounds/play/…`) SHALL be unchanged

#### Scenario: Deterministic clear match is selected without LLM

- **WHEN** the orchestrator receives a voice/MCP on-demand request and the resolver returns N candidates from the merged path
- **AND** exactly one candidate's resolver-provided score is above `HIGH_CONFIDENCE`
- **AND** that candidate's score exceeds the next-best by at least `MARGIN`
- **THEN** the orchestrator selects that candidate without invoking the ranker
- **AND** logs `rank_path: "deterministic_clear"` with the chosen `programme_id`, `title`, and score

#### Scenario: Ambiguous query is resolved by the ranker over the merged list

- **WHEN** the orchestrator receives a non-empty candidate set from the merged path and no single candidate is a deterministic clear match
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator sends one multiple-choice question to Kev whose options are the plausible candidates' titles in the resolver's score order, followed by `none`
- **AND** titles that are equal ignoring case and surrounding spaces are offered once, as the highest-scoring of them
- **AND** the request does NOT expose the per-candidate tier annotation or the `phonetic` flag
- **AND** if Kev's top choice is a title with a probability at or above the play threshold, the orchestrator selects that candidate
- **AND** logs `rank_path: "llm_ranked"` with the chosen index

#### Scenario: Non-empty set below the plausibility floor still reaches the LLM

- **WHEN** the orchestrator receives a non-empty candidate set and no candidate's resolver-provided score reaches `MIN_PLAUSIBLE` (e.g. the heard query is an episode title but every candidate title scored low)
- **THEN** the orchestrator SHALL send the full candidate set to the ranker rather than refusing outright
- **AND** logs an attribute indicating the plausibility floor was not met (`below_min_plausible: true`)
- **AND** if the ranker's top choice is a title at or above the play threshold, the orchestrator selects that candidate, logs `rank_path: "llm_ranked"` and proceeds to playback

#### Scenario: The ranker finds no confident match

- **WHEN** Kev's top choice is `none` at any probability, or is a title whose probability is below the ask threshold
- **THEN** the orchestrator treats the resolution as `unknown_entity`
- **AND** does NOT proceed to playback and does NOT ask
- **AND** logs `rank_path: "llm_none"`
- **WHEN** Kev's reply does not parse, lacks a probability for its choice, or names an option that was not offered
- **THEN** the orchestrator treats the resolution as `unknown_entity`
- **AND** logs `rank_path: "llm_invalid"`

#### Scenario: Empty candidate list is refused as low confidence

- **WHEN** the merged path returns zero candidates for the query
- **THEN** the orchestrator treats the resolution as `unknown_entity` without invoking the ranker
- **AND** logs `rank_path: "low_confidence"`
- **AND** `rank_path: "low_confidence"` SHALL be reserved for the empty-list case so it is distinguishable from a populated set that the ranker declined

#### Scenario: An unreachable ranker does not fall back to a deterministic first-pick

- **WHEN** every attempt to reach Kev fails (timeout, connection refused, transport error, or a non-success status)
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT select the highest-scoring candidate and proceed to playback as if the deterministic match had been clear
- **AND** SHALL NOT ask any other model to rank the candidates
- **AND** the resolution is `Ambiguous` and confirmation is sought (see "On-demand resolution produces one verdict, and confirms the no-opinion paths")
- **AND** logs `rank_path: "fallback_no_opinion"` with the failure reason, replacing the former `"fallback_deterministic"` label

#### Scenario: An unreachable ranker with nothing plausible is refused

- **WHEN** every attempt to reach Kev fails
- **AND** no candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT blind-play a candidate
- **AND** SHALL NOT ask any other model to rank the candidates
- **AND** treats the resolution as `unknown_entity`
- **AND** logs `rank_path: "fallback_low_confidence"` with the failure reason

#### Scenario: A candidate echoed back to the resolver is accepted whole

- **WHEN** the orchestrator posts a chosen candidate to `POST /resolve/chosen` or `POST /play/chosen`
- **THEN** the resolver SHALL accept the full candidate object, including the `phonetic` field, without rejecting it as an unknown property
- **AND** the resolver SHALL ignore `phonetic` when resolving or playing — it is an orchestrator-side decision input only

### Requirement: On-demand resolution produces one verdict, and confirms the no-opinion paths

The orchestrator's on-demand path SHALL collapse to exactly one of three verdicts — `Confident(pick)`, `Ambiguous { pick, alternatives }`, or `Nothing` — and SHALL NOT play a candidate it has formed no positive opinion about.

- `Confident(pick)` SHALL play immediately. A deterministic-clear hit, and a ranker pick at or above the play threshold, are both `Confident`.
- `Ambiguous { pick, alternatives }` SHALL open a closed, candidate-backed `PickFrom` clarification over the shortlist already in hand at the decision point, and SHALL NOT play anything until the user answers.
- `Nothing` SHALL refuse as `unknown_entity`.

An answer to a `PickFrom` clarification is the user's own choice. When the answered candidate is still in the shortlist the resolver returns for it (matched by `programme_id`), the orchestrator SHALL treat it as `Confident` and SHALL NOT ask the ranker again. Without this rule an unsure ranker answer on the answer turn would be refused, because a follow-up turn cannot open another window.

The ranker's confidence SHALL be split into three bands by two thresholds, the **play threshold** (default 0.6) and the **ask threshold** (default 0.4), both configurable without a code change:

| Ranker's top choice | Verdict |
|---|---|
| A title with probability ≥ play threshold | `Confident` (unless a trigger below applies) |
| A title with ask threshold ≤ probability < play threshold | `Ambiguous` |
| A title with probability < ask threshold, or `none` at any probability | `Nothing` |

The thresholds are tied to the temperature Kev serves at. That temperature SHALL be pinned in deployment, and the ranker liveness probe SHALL report a served temperature that differs from the configured one as degraded.

Confirmation SHALL fire on exactly three triggers, and on no others:

1. **No opinion was ever formed** — every attempt to reach the ranker failed and at least one candidate cleared `MIN_PLAUSIBLE`. Logged as `confirm_trigger: "no_opinion"`, with `rank_path: "fallback_no_opinion"` (the rename of `fallback_deterministic`).
2. **The match was made by sound, not by tokens** — the candidate that would otherwise be played carries `phonetic: true`, on whichever path selected it. Logged as `confirm_trigger: "phonetic"`, leaving `rank_path` at whatever the selecting path produced.
3. **The ranker is unsure** — the ranker's top choice is a title in the ask band. Logged as `confirm_trigger: "unsure"`, with `rank_path: "llm_ranked"`.

The confirmation trigger SHALL be logged as its own attribute and SHALL NOT be expressed as a `rank_path` value. `rank_path` answers "how did ranking go?", and the two questions come apart: the phonetic and unsure triggers fire on turns where the ranker was demonstrably alive and answered (`rank_path: "llm_ranked"`). Collapsing them would silently move such a turn out of the `llm_ranked` bucket that the `log-aggregation` ranker-health alert counts as a success, changing that rule's denominator as a side effect of a change that has nothing to do with ranker health.

When more than one trigger applies to the same turn, `confirm_trigger` SHALL be the first that applies in the order `"no_opinion"`, `"phonetic"`, `"unsure"`. `"no_opinion"` is the strongest statement, describing a turn in which nothing formed a judgement at all; `"phonetic"` is categorical evidence about the candidate, whatever the ranker's confidence.

The `confirm_trigger` attribute's **presence is conditional on which branch produced the log event**, and a consumer cannot infer this from the value set alone:

- On an event recording a **selected candidate**, `confirm_trigger` SHALL always be present, taking the sentinel value `"none"` when no trigger applies. It is emitted unconditionally rather than only on confirmed turns so that the event keeps a fixed field shape and the value set stays closed at `"no_opinion" | "phonetic" | "unsure" | "none"` — a query may therefore treat its absence on such an event as a defect, and MAY count `"none"` to obtain the unconfirmed-selection rate directly.
- On an event recording a **refusal reached without any confirmation having been offered** — an empty candidate list, a ranker decline (`none` or a title below the ask threshold), a malformed ranker reply, or the ranker unreachable with nothing plausible — `confirm_trigger` SHALL NOT be present. Such a turn selected nothing, so there is no candidate whose selection could be confirmed, and emitting `"none"` there would assert a decision that was never reached. (A refusal caused by an *unanswered* confirmation is a different event and does carry the attribute — see "Low-confidence on-demand match is treated as not-found".)
- The `deterministic_clear` and `low_confidence` events SHALL NOT carry the attribute. Neither branch evaluates a confirmation trigger at all: the first is the fast path, which SHALL NOT confirm (see "The fast path never opens a window"), and the second selected nothing.

Every event on the ranker branch — selected or refused — SHALL carry the ranker's answer so the bands can be re-cut from real turns: `ranker_choice` (the title Kev chose, or `none`), `ranker_p` (the probability of that choice) and `ranker_band` (`play`, `ask` or `refuse`). When the ranker could not be reached or its reply was malformed, these three attributes SHALL be absent, and the failure reason SHALL be logged instead.

A ranker pick in the ask band SHALL be confirmed only where a follow-up window can open. On a channel that cannot open one, and on a turn that itself arrived through a follow-up window, the turn SHALL refuse as `unknown_entity` rather than play. The same holds for the other two triggers.

A weak `none` — `none` as the top choice at a low probability — SHALL be a refusal, not a question.

An unanswered clarification SHALL play nothing. Treating silence as tacit assent would be blind play with added latency, and would break the guarantee that a sound-alike never plays without a human saying yes. At most one confirmation SHALL be offered per turn.

#### Scenario: The confirmation trigger is logged as its own attribute with a closed value set

- **WHEN** the orchestrator logs a selected candidate on the ranker branch
- **THEN** the event carries a `confirm_trigger` attribute whose value is one of `"no_opinion"`, `"phonetic"`, `"unsure"` or `"none"`
- **AND** no `confirm_trigger` value is also a `rank_path` value, so the two dimensions can be queried independently
- **AND** `rank_path` on that event is unchanged by the presence or value of `confirm_trigger` — in particular a confirmed ranker pick still logs `rank_path: "llm_ranked"`
- **WHEN** the orchestrator logs a refusal that was reached without offering a confirmation
- **THEN** the event carries no `confirm_trigger` attribute

#### Scenario: An unreachable ranker with a plausible candidate asks instead of playing

- **WHEN** every attempt to reach Kev fails
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **AND** the turn can open a follow-up window
- **THEN** the orchestrator SHALL NOT play any candidate on the strength of the deterministic score alone
- **AND** opens a `PickFrom` clarification over the plausible candidates, offering the highest-scoring one first
- **AND** logs `rank_path: "fallback_no_opinion"` and `confirm_trigger: "no_opinion"` with the failure reason

#### Scenario: A confident ranker pick plays

- **WHEN** Kev's top choice is a title with a probability at or above the play threshold (0.6 by default)
- **AND** the chosen candidate does not carry `phonetic: true`
- **THEN** the verdict is `Confident` and the candidate plays with no confirmation
- **AND** the event logs `rank_path: "llm_ranked"`, `confirm_trigger: "none"` and `ranker_band: "play"`

#### Scenario: An unsure ranker pick asks which programme was meant

- **WHEN** the user asks for an on-demand programme by voice
- **AND** Kev's top choice is a title with a probability at or above the ask threshold (0.4 by default) and below the play threshold (0.6 by default)
- **THEN** nothing plays
- **AND** the box says "I'm not sure. Did you mean A, B, or C?", naming Kev's choice first and then the rest of the shortlist, at most three titles
- **AND** a no-wake `PickFrom` follow-up window opens over those titles
- **AND** the event logs `rank_path: "llm_ranked"`, `confirm_trigger: "unsure"` and `ranker_band: "ask"`

#### Scenario: An unsure ranker pick is refused where no window can open

- **WHEN** Kev's top choice is a title in the ask band
- **AND** the request came through a channel that cannot open a follow-up window (`/say`, WhatsApp, or the MCP tool surface), or the turn itself arrived through a follow-up window
- **THEN** nothing plays and no window opens
- **AND** the turn refuses as `unknown_entity`

#### Scenario: A weak ranker pick is refused without asking

- **WHEN** Kev's top choice is a title with a probability below the ask threshold
- **THEN** nothing plays and no window opens
- **AND** the turn refuses as `unknown_entity`
- **AND** the event logs `rank_path: "llm_none"` and `ranker_band: "refuse"`, with no `confirm_trigger`

#### Scenario: A weak none is still a refusal

- **WHEN** Kev's top choice is `none`, even at a probability below the ask threshold
- **THEN** nothing plays and no window opens
- **AND** the turn refuses as `unknown_entity`
- **AND** the event logs `rank_path: "llm_none"`, `ranker_choice: "none"` and `ranker_band: "refuse"`

#### Scenario: The ranker's probability is on every ranker log event

- **WHEN** Kev answers, on any band
- **THEN** the orchestrator's rank event carries `ranker_choice`, `ranker_p` and `ranker_band`
- **AND** `ranker_p` is the probability Kev gave its top choice, as a number between 0 and 1
- **WHEN** Kev could not be reached, or its reply was malformed
- **THEN** the rank event carries none of `ranker_choice`, `ranker_p` or `ranker_band`, and carries the failure reason

#### Scenario: The thresholds are settings

- **WHEN** the play and ask thresholds are set in the orchestrator's environment
- **THEN** the bands use the configured values
- **WHEN** either value is outside 0 to 1, or the ask threshold is above the play threshold
- **THEN** both fall back to 0.6 and 0.4 and the orchestrator logs a warning at startup

#### Scenario: A sound-alike is never played without a spoken yes

- **WHEN** the candidate the orchestrator would play carries `phonetic: true`
- **THEN** the orchestrator SHALL open a `PickFrom` clarification rather than proceed to playback
- **AND** this SHALL hold whichever path selected it, including a ranker pick at or above the play threshold
- **AND** logs `confirm_trigger: "phonetic"` alongside the `rank_path` the selecting path produced, which for a ranker pick remains `"llm_ranked"`; on the unreachable-ranker path the trigger precedence applies and the event logs `confirm_trigger: "no_opinion"` instead

#### Scenario: The confirmation is closed and candidate-backed

- **WHEN** the orchestrator opens a clarification for any trigger
- **THEN** the clarification's kind is `PickFrom` and its `candidates` list is non-empty
- **AND** each offered candidate carries the resolver candidate's `programme_id` as its id and its `title` as its label
- **AND** the skill outcome carries no `confirmation` alongside it (the documented mutual exclusion)

#### Scenario: An answer plays the named candidate and an out-of-set answer does not

- **WHEN** the user answers with one of the offered candidates
- **THEN** the orchestrator re-enters the originating skill on a new epoch and plays that candidate
- **WHEN** the reply resolves to an id that was not offered
- **THEN** it is discarded and nothing plays

#### Scenario: An answer to the question plays the chosen candidate without asking the ranker again

- **GIVEN** the box asked "I'm not sure. Did you mean A, B, or C?" and the user answered with one of the offered titles
- **AND** that candidate is in the shortlist the resolver returns for the answer, matched by `programme_id`
- **WHEN** the answer turn resolves
- **THEN** the chosen candidate plays
- **AND** no ranker request is made for that turn, even where the ranker would have been unsure of the title on its own

#### Scenario: Silence plays nothing

- **WHEN** the clarification window closes on its deadline with no resolved reply
- **THEN** nothing plays
- **AND** the turn ends as an unfulfilled request, not as a played best guess

#### Scenario: The fast path never opens a window

- **WHEN** the resolution is a deterministic clear match or a resolver catalog short-circuit
- **THEN** no clarification is opened and playback starts on the existing fast path
- **AND** the ranker is not called, so the added latency of this requirement on such a turn is zero
- **AND** a candidate carrying `phonetic: true` SHALL NOT be eligible for deterministic-clear selection at all, whatever its score and however the `HIGH_CONFIDENCE` threshold is configured — the fast path is the one arm that plays without evaluating a confirmation trigger, so the D6 guarantee that a sound-alike never auto-plays SHALL be enforced by the selection itself and not by two independently configured thresholds happening to agree

### Requirement: Ranker liveness is probed continuously and surfaced on orchestrator health

The orchestrator SHALL run a synthetic liveness probe of the on-demand ranker on a background schedule independent of user traffic, and SHALL surface its most recent outcome on `GET /health`. The probe SHALL invoke the same Kev ranking call the live resolution path uses, with a fixed candidate list of at least two titles and a query that is unambiguous against that list. It SHALL NOT reimplement any part of the ranking call, SHALL NOT trigger playback, audio output, or a resolver request, and SHALL NOT require a user turn to have occurred.

An outcome in which Kev's top choice is one of the listed titles SHALL be reported as healthy, at any probability. A transport failure, a malformed reply, and a top choice of `none` on the unambiguous probe query SHALL each be reported as degraded, with a reason that distinguishes them. The probe SHALL NOT require the model to choose a specific title: demanding a particular pick would make ordinary model variation read as a failure.

On the same schedule the probe SHALL read the temperature Kev reports it is serving at, and SHALL report degraded, with a reason naming both values, when it differs from the configured temperature by more than 0.01. The play and ask thresholds are only meaningful at the temperature they were cut for.

The probe interval SHALL default to 15 minutes and SHALL be overridable by environment variable. The first probe SHALL NOT fire at process start; it SHALL be delayed so a cold start is not competing with the existing startup warm-up work.

This probe complements, and does not replace, the `log-aggregation` capability's 24-hour `rank_path` fallback-rate alert. That alert requires a minimum number of ranker-branch outcomes before it may fire and therefore cannot distinguish a healthy ranker from an absence of on-demand traffic; this probe is traffic-independent and closes exactly that gap. A degraded probe raises the provisioned ranker-probe alert, so a Kev outage is noticed without anyone speaking to the box.

#### Scenario: A working ranker reports healthy

- **WHEN** the background probe runs and Kev's top choice is one of the listed titles
- **AND** Kev reports the configured temperature
- **THEN** the `ranker` block of orchestrator `GET /health` reports the healthy status
- **AND** it carries the timestamp of that probe
- **AND** it carries no degradation reason

#### Scenario: An unreachable ranker reports degraded, not silence

- **WHEN** the background probe runs and every attempt to reach Kev fails
- **THEN** the `ranker` block reports the degraded status with a reason naming the transport failure
- **AND** it carries the timestamp of that probe

#### Scenario: A responding-but-broken ranker is distinguished from an unreachable one

- **WHEN** the background probe runs and Kev answers with a malformed reply, or with `none` for the unambiguous probe query
- **THEN** the `ranker` block reports the degraded status
- **AND** the reason distinguishes the answered-wrong case from a transport failure

#### Scenario: A ranker serving at the wrong temperature reports degraded

- **WHEN** the background probe runs and Kev reports a temperature that differs from the configured one by more than 0.01
- **THEN** the `ranker` block reports the degraded status
- **AND** the reason names the configured and the served temperature

#### Scenario: A probe that has never run is not reported as healthy

- **WHEN** orchestrator `GET /health` is requested before the first probe has completed
- **THEN** the `ranker` block reports an unknown status, distinct from both healthy and degraded
- **AND** its last-probe timestamp is null

#### Scenario: The probe does not fire on a health poll

- **WHEN** orchestrator `GET /health` is polled any number of times
- **THEN** no ranking call is issued by the health handler
- **AND** the `ranker` block is served from the cached outcome of the background probe

