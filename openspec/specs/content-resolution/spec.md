# content-resolution

## Purpose
Select the simplest content tier that can fulfil a playback request, falling back to more complex tiers on failure.
## Requirements
### Requirement: Tier ordering by content type

The resolver SHALL try tiers in order of simplicity for each content type. For on-demand audio, "simplest first" is implemented as a parallel Tier 1 + Tier 3 search whose merged candidate set feeds the orchestrator's on-demand ranker — with a short-circuit when Tier 1 alone produces a deterministic-clear hit.

#### Scenario: Live radio tier order uses URL-producing Tier 2 first

- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "..." }`
- **THEN** the resolver tries Tier 2 live-radio resolution first
- **AND** Tier 2 produces a deterministic streamable DASH manifest URL derived from the canonical BBC station ID
- **AND** the resolver falls back to Tier 3 browser-assisted resolution if Tier 2 cannot produce a usable URL (e.g. station not in deterministic list)

#### Scenario: On-demand audio runs Tier 1 and Tier 3 in parallel and merges candidates

- **WHEN** the resolver receives `POST /resolve { kind: "audio", name: "..." }`
- **THEN** the resolver runs the Tier 1 curated-catalog lookup (name → PID → RSS metadata) and the Tier 3 ARIA browser search concurrently
- **AND** waits for both legs (subject to the deterministic-clear short-circuit below)
- **AND** merges results into a single candidate list of `[{ programme_id, title, href }]`, deduped by `programme_id`
- **AND** when the same `programme_id` appears via both tiers, the Tier 1 candidate SHALL be the surviving entry
- **AND** each candidate carries a server-side tier annotation (`tier1` or `tier3`) that is NOT serialised into the orchestrator's ranker prompt
- **AND** does NOT use CSS selectors (e.g. `a[href*="/sounds/play/"]`) to pick a winner

#### Scenario: Deterministic-clear Tier 1 hit short-circuits Tier 3

- **WHEN** the resolver runs the merged on-demand path
- **AND** the Tier 1 leg returns exactly one curated-catalog candidate whose normalised-title score against the heard query exceeds the `HIGH_CONFIDENCE` threshold by at least `MARGIN`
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

- **WHEN** the orchestrator's on-demand candidate ranking, applied to the merged Tier 1 + Tier 3 candidate list, produces no candidate scoring above `MIN_PLAUSIBLE`
- **OR** the LLM ranking returns `{ "index": null }` (or an invalid index) for an ambiguous candidate set
- **THEN** the orchestrator surfaces the result as HTTP 404 with `error.kind: "unknown_entity"`
- **AND** does NOT play any candidate as a "best guess"
- **AND** the rank decision (`rank_path: "low_confidence"` or `"llm_none"`) appears in orchestrator logs

#### Scenario: All tiers exhausted

- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason

### Requirement: Resolver validates VPN before Tier 2 API access
The resolver SHALL check VPN readiness before performing Tier 2 BBC API requests. Because the resolver lives inside Gluetun's `bbc` netns, the check is introspective (an in-netns geo-IP probe cached for ~10s) rather than a cross-service `/health` call. The orchestrator SHALL NOT make a VPN pre-flight before calling the resolver; the resolver surfaces the state via typed error responses.

#### Scenario: VPN is available, Tier 2 API request proceeds
- **WHEN** the resolver receives a request requiring Tier 2 (BBC API access required)
- **AND** the in-netns geo-IP probe confirms `GB`
- **THEN** the resolver performs the MediaSelector call directly from inside `bbc`
- **AND** the response is processed assuming UK geographic access

#### Scenario: VPN is not available, Tier 2 API request is not attempted
- **WHEN** the resolver receives a Tier 2 request
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country
- **THEN** the resolver does NOT attempt the Tier 2 API request
- **AND** falls back to Tier 1 (RSS-based content) for podcasts (which does not require VPN)
- **OR** returns HTTP 503 with `error.kind: "vpn_unavailable"` for live-radio and on-demand requests that cannot be served by Tier 1

#### Scenario: Health check cannot be determined, Tier 2 API request is deferred
- **WHEN** the in-netns geo-IP probe times out or errors
- **THEN** the resolver treats VPN as unavailable
- **AND** does not attempt Tier 2 / Tier 3 paths that require it
- **AND** falls back to Tier 1 if applicable, otherwise returns HTTP 503

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation (live radio, podcast, on-demand) to the resolver via `POST /resolve`. The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, Tier 3 browser-driving code, BBC ID cookies, or tier-selection logic. The orchestrator's only job in the resolution pipeline is to translate MCP tool inputs into `content_ref` shapes, post them to the resolver, and translate the response into the slice-5 MCP envelope.

#### Scenario: Orchestrator has no resolution-tier code

- **WHEN** an operator inspects `crates/radiobox-orchestrator/src/`
- **THEN** there are no `tier1_rss.rs`, `tier2_api.rs`, or `tier3_browser.rs` files in production paths
- **AND** the orchestrator's only resolution module is a thin HTTP client targeting `${RESOLVER_URL}/resolve`

#### Scenario: MCP envelope shape is unchanged

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` with the same fields the slice-5 contract test asserts

#### Scenario: Resolver-unreachable surfaces as a typed error

- **WHEN** the orchestrator's HTTP call to the resolver times out, connect-refuses, or returns a non-2xx body that doesn't match the documented error schema
- **THEN** the orchestrator's MCP envelope reports `ok: false` with `error.kind: "resolver_unreachable"` (HTTP 503) for connection-level failures
- **OR** maps the resolver's typed error (`unknown_entity`, `tier_exhausted`, `vpn_unavailable`, `browser_unavailable`, `upstream_bad`, `validation`) into the corresponding MCP envelope kind

### Requirement: On-demand candidate extraction and ranking

The on-demand path SHALL extract candidates from the merged Tier 1 (curated-catalog RSS lookup) and Tier 3 (BBC Sounds search ARIA snapshot) sources, and the orchestrator SHALL rank candidates against the heard query before any VPID resolution. The resolver MUST NOT trust the first audio result on the search page as authoritative when more than one candidate exists, and the curated catalog SHALL function as a fast-path optimisation rather than a hard membership gate.

Ranking is performed by the orchestrator (root netns, Rust) so the LLM call does not cross the `bbc` netns boundary. The resolver MUST NOT call Ollama. The resolver returns a typed candidate list `[{ programme_id, title, href }]`; the orchestrator chooses one (or none) and asks the resolver to play the chosen candidate. The candidate's tier annotation flows through to playback (see "Tier ordering by content type").

#### Scenario: Deterministic clear match is selected without LLM

- **WHEN** the orchestrator receives a voice/MCP on-demand request and the resolver returns N candidates from the merged path
- **AND** exactly one candidate's normalised title scores above `HIGH_CONFIDENCE` against the normalised query
- **AND** that candidate's score exceeds the next-best by at least `MARGIN`
- **THEN** the orchestrator selects that candidate without invoking Ollama
- **AND** logs `rank_path: "deterministic_clear"` with the chosen `programme_id`, `title`, and score

#### Scenario: Ambiguous query is resolved by LLM ranking over the merged list

- **WHEN** the orchestrator receives candidates from the merged path and no single candidate scores above `HIGH_CONFIDENCE` with sufficient margin
- **AND** at least one candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator sends a single constrained ranking prompt to the configured Ollama model (`gemma4:e4b` by default)
- **AND** the prompt asks the model to return `{ "index": <int> | null, "reason": <string> }` over the candidate set
- **AND** the prompt does NOT expose the per-candidate tier annotation to the model
- **AND** if the response is a valid in-range index, the orchestrator selects that candidate
- **AND** logs `rank_path: "llm_ranked"` with the chosen index and the model's `reason`

#### Scenario: LLM returns "no confident match"

- **WHEN** the LLM ranking call returns `{ "index": null }` (or a malformed response, or an out-of-range index)
- **THEN** the orchestrator treats the resolution as `unknown_entity`
- **AND** does NOT proceed to playback
- **AND** logs `rank_path: "llm_none"` (or `"llm_invalid"` for malformed responses)

#### Scenario: Ollama unreachable falls back to deterministic first-pick

- **WHEN** the orchestrator's Ollama call errors (timeout, connection refused, transport error)
- **AND** at least one candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator selects the highest-scoring deterministic candidate
- **AND** proceeds to playback as if the deterministic match had been clear
- **AND** logs `rank_path: "fallback_deterministic"` with the Ollama failure reason

### Requirement: Resolver logs catalog short-circuit observability

The resolver SHALL log structured observability data for every on-demand `kind: "audio"` request so the team can measure how often the curated catalog short-circuit fires versus how often the merged Tier 1 + Tier 3 path runs to completion. This data is the input for future decisions about retiring or reshaping the curated catalog.

#### Scenario: Short-circuit log line on a curated-catalog hit

- **WHEN** the resolver short-circuits Tier 3 because Tier 1 produced a deterministic-clear hit
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "catalog_short_circuit"`, `tier1_count`, `short_circuited_tier3: true`, and the chosen `programme_id`

#### Scenario: Merged-path log line when the catalog does not win outright

- **WHEN** the resolver runs the merged path to completion (no short-circuit)
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "merged"`, `tier1_count`, `tier3_count`, `merged_count`, and `short_circuited_tier3: false`

