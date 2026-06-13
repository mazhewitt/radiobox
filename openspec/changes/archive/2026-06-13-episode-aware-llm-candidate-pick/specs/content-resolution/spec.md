## MODIFIED Requirements

### Requirement: On-demand candidate extraction and ranking

The on-demand path SHALL extract candidates from the merged Tier 1 (curated-catalog RSS lookup) and Tier 3 (BBC Sounds search ARIA snapshot) sources, and the orchestrator SHALL rank candidates against the heard query before any VPID resolution. The resolver MUST NOT trust the first audio result on the search page as authoritative when more than one candidate exists, and the curated catalog SHALL function as a fast-path optimisation rather than a hard membership gate.

For Tier 3 on-demand **episode** results (`/sounds/play/…`, `/sounds/series/…`), the resolver SHALL populate each candidate's `title` with the episode-distinguishing text — the programme brand together with its season/sub-series and episode title — derived from the search result's child text nodes, NOT the programme brand name alone. Brand-level results (`/sounds/brand/…`) MAY carry the brand title alone. The candidate list shape `[{ programme_id, title, href }]` is unchanged; only the `title` content becomes episode-aware.

Ranking is performed by the orchestrator (root netns, Rust) so the LLM call does not cross the `bbc` netns boundary. The resolver MUST NOT call Ollama. The resolver returns a typed candidate list `[{ programme_id, title, href }]`; the orchestrator chooses one (or none) and asks the resolver to play the chosen candidate. The candidate's tier annotation flows through to playback (see "Tier ordering by content type").

The orchestrator's deterministic token-overlap score SHALL NOT, on its own, cause a non-empty candidate set to be refused. The `MIN_PLAUSIBLE` threshold acts as a fast-path/subset signal, not a hard gate: when no candidate is a deterministic clear match, the orchestrator SHALL consult the LLM ranker over the candidates. The orchestrator SHALL refuse the resolution (`unknown_entity`) only when the candidate list is empty, or when the LLM returns no confident match, or (when the LLM is unreachable) when no candidate reaches `MIN_PLAUSIBLE`.

#### Scenario: Episode results carry episode-aware titles

- **WHEN** the resolver parses a Tier 3 BBC Sounds search result for an on-demand episode whose page exposes a brand plus season and episode title (e.g. brand "Politically", season "Ten Years After Brexit", episode "1. The Economy")
- **THEN** the resulting candidate's `title` SHALL include the season and episode text (e.g. "Politically — Ten Years After Brexit — 1. The Economy"), not "Politically" alone
- **AND** the candidate's `programme_id` and `href` (`/sounds/play/…`) SHALL be unchanged

#### Scenario: Deterministic clear match is selected without LLM

- **WHEN** the orchestrator receives a voice/MCP on-demand request and the resolver returns N candidates from the merged path
- **AND** exactly one candidate's normalised title scores above `HIGH_CONFIDENCE` against the normalised query
- **AND** that candidate's score exceeds the next-best by at least `MARGIN`
- **THEN** the orchestrator selects that candidate without invoking Ollama
- **AND** logs `rank_path: "deterministic_clear"` with the chosen `programme_id`, `title`, and score

#### Scenario: Ambiguous query is resolved by LLM ranking over the merged list

- **WHEN** the orchestrator receives a non-empty candidate set from the merged path and no single candidate is a deterministic clear match
- **AND** at least one candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator sends a single constrained ranking prompt over the plausible candidates to the configured Ollama model (`gemma4:e4b-nvfp4` by default)
- **AND** the prompt asks the model to return `{ "index": <int> | null, "reason": <string> }` over the candidate set
- **AND** the prompt does NOT expose the per-candidate tier annotation to the model
- **AND** if the response is a valid in-range index, the orchestrator selects that candidate
- **AND** logs `rank_path: "llm_ranked"` with the chosen index and the model's `reason`

#### Scenario: Non-empty set below the plausibility floor still reaches the LLM

- **WHEN** the orchestrator receives a non-empty candidate set and no candidate's deterministic token-overlap score reaches `MIN_PLAUSIBLE` (e.g. the heard query is an episode title but every candidate title scored low)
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
- **AND** at least one candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator selects the highest-scoring deterministic candidate
- **AND** proceeds to playback as if the deterministic match had been clear
- **AND** logs `rank_path: "fallback_deterministic"` with the Ollama failure reason

#### Scenario: Ollama unreachable with nothing plausible is refused

- **WHEN** the orchestrator's Ollama call errors
- **AND** no candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator SHALL NOT blind-play a candidate
- **AND** treats the resolution as `unknown_entity`
- **AND** logs `rank_path: "fallback_low_confidence"` with the Ollama failure reason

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

- **WHEN** the orchestrator's on-demand candidate ranking, applied to the merged Tier 1 + Tier 3 candidate list, yields no playable choice — specifically the candidate list is empty, OR the LLM ranking returns `{ "index": null }` or a malformed/out-of-range response, OR (when Ollama is unreachable) no candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator surfaces the result as HTTP 404 with `error.kind: "unknown_entity"`
- **AND** does NOT play any candidate as a "best guess"
- **AND** the deterministic token-overlap score alone SHALL NOT cause this outcome for a non-empty candidate set: a populated set in which nothing clears `MIN_PLAUSIBLE` is sent to the LLM ranker, not refused outright
- **AND** the rank decision appears in orchestrator logs as one of `rank_path: "low_confidence"` (empty list), `"llm_none"` (LLM returned null), `"llm_invalid"` (malformed/out-of-range LLM response), or `"fallback_low_confidence"` (Ollama unreachable with nothing plausible)

#### Scenario: All tiers exhausted

- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason
