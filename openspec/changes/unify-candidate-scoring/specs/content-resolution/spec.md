# content-resolution — delta

## ADDED Requirements

### Requirement: Single canonical candidate scorer

The resolver SHALL own the single deterministic scorer used everywhere a
candidate title is compared against a heard query: the Tier 1 pass, the
deterministic-clear short-circuit gate, the merged-list sort, the
`POST /resolve { kind: "on_demand" }` debug path, and — via scores carried on
the candidate payload — the orchestrator's threshold decisions. No other
component SHALL implement or duplicate title scoring, and the stop-word list
SHALL be defined exactly once.

The scorer SHALL be symmetric: `min(coverage-of-query-tokens-by-title,
coverage-of-title-tokens-by-query)` over normalised token sets, so a query
that is a strict subset of a longer title cannot score as an exact match.

Normalisation SHALL be Unicode-aware: tokens are maximal runs of Unicode
alphanumeric characters, lowercased. Non-Latin script tokens SHALL survive
normalisation and count toward title coverage; normalisation SHALL NOT reduce
a mixed-script title to its Latin subset.

A query whose normalised, stop-word-stripped form is a single token SHALL NOT
score in the `HIGH_CONFIDENCE` auto-play/short-circuit band against any title
unless that title also normalises to exactly the same single token; against
multi-token titles a single shared token SHALL be capped below
`HIGH_CONFIDENCE`.

#### Scenario: Mixed-script title cannot be auto-played on its Latin token alone

- **WHEN** the heard query is "the fit programme" and the catalog contains a
  programme titled "FIT ज़िंदगी"
- **THEN** the non-Latin title token survives normalisation and the symmetric
  score is at most min(1.0, 0.5) = 0.5
- **AND** the Tier 1 short-circuit does NOT fire and the candidate reaches
  the merged set below `HIGH_CONFIDENCE`, leaving the decision to the LLM
  ranker (or to explicit user confirmation), never auto-play

#### Scenario: Single-token exact match keeps working

- **WHEN** the heard query normalises to the single token "pm" and a
  candidate title also normalises to exactly "pm"
- **THEN** the score is 1.0 and the candidate remains eligible for
  deterministic-clear selection and the Tier 1 short-circuit

#### Scenario: Subset match stays blocked from the auto-play band

- **WHEN** the heard query is "today" and a candidate title is
  "Farming Today"
- **THEN** the symmetric score is below `HIGH_CONFIDENCE` (one shared token
  out of two title tokens)
- **AND** the candidate is neither short-circuited by the resolver nor
  deterministic-cleared by the orchestrator

#### Scenario: The orchestrator never recomputes scores

- **WHEN** an operator inspects `crates/radiobox-orchestrator/src/`
- **THEN** there is no title-scoring or query-normalisation implementation in
  production paths; the orchestrator's threshold logic consumes the `score`
  field carried on each candidate returned by `POST /resolve/candidates`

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
- **AND** merges results into a single candidate list of `[{ programme_id, title, href, score }]`, deduped by `programme_id` and sorted by the canonical scorer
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

### Requirement: On-demand candidate extraction and ranking

The on-demand path SHALL extract candidates from the merged Tier 1 (curated-catalog RSS lookup) and Tier 3 (BBC Sounds search ARIA snapshot) sources, and the orchestrator SHALL rank candidates against the heard query before any VPID resolution. The resolver MUST NOT trust the first audio result on the search page as authoritative when more than one candidate exists, and the curated catalog SHALL function as a fast-path optimisation rather than a hard membership gate.

For Tier 3 on-demand **episode** results (`/sounds/play/…`, `/sounds/series/…`), the resolver SHALL populate each candidate's `title` with the episode-distinguishing text — the programme brand together with its season/sub-series and episode title — derived from the search result's child text nodes, NOT the programme brand name alone. Brand-level results (`/sounds/brand/…`) MAY carry the brand title alone. The candidate list shape is `[{ programme_id, title, href, score }]`; the `title` content is episode-aware and `score` is the canonical scorer's value for the candidate against the heard query.

Ranking is performed by the orchestrator (root netns, Rust) so the LLM call does not cross the `bbc` netns boundary. The resolver MUST NOT call Ollama. The resolver returns a typed candidate list `[{ programme_id, title, href, score }]`; the orchestrator applies its thresholds (`HIGH_CONFIDENCE`, `MIN_PLAUSIBLE`, `MARGIN` — current semantics and env overrides unchanged) to the resolver-provided scores, chooses one candidate (or none), and asks the resolver to play the chosen candidate. The orchestrator SHALL NOT recompute deterministic scores. The candidate's tier annotation flows through to playback (see "Tier ordering by content type").

The resolver-provided deterministic score SHALL NOT, on its own, cause a non-empty candidate set to be refused. The `MIN_PLAUSIBLE` threshold acts as a fast-path/subset signal, not a hard gate: when no candidate is a deterministic clear match, the orchestrator SHALL consult the LLM ranker over the candidates. The orchestrator SHALL refuse the resolution (`unknown_entity`) only when the candidate list is empty, or when the LLM returns no confident match, or (when the LLM is unreachable) when no candidate reaches `MIN_PLAUSIBLE`.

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
- **AND** the prompt does NOT expose the per-candidate tier annotation to the model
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

#### Scenario: Ollama unreachable falls back to deterministic first-pick

- **WHEN** the orchestrator's Ollama call errors (timeout, connection refused, transport error)
- **AND** at least one candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator selects the candidate with the highest resolver-provided score
- **AND** proceeds to playback as if the deterministic match had been clear
- **AND** logs `rank_path: "fallback_deterministic"` with the Ollama failure reason

#### Scenario: Ollama unreachable with nothing plausible is refused

- **WHEN** the orchestrator's Ollama call errors
- **AND** no candidate's resolver-provided score is above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT blind-play a candidate
- **AND** treats the resolution as `unknown_entity`
- **AND** logs `rank_path: "fallback_low_confidence"` with the Ollama failure reason
