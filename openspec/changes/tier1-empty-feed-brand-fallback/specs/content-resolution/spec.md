## ADDED Requirements

### Requirement: Empty or missing Tier 1 feed falls back to the Sounds brand

When a candidate carrying `source: "tier1"` fails on the Tier 1 RSS path because its feed parsed with zero items (`miss_reason = "empty_feed"`) or does not exist (`miss_reason = "not_found"`), the resolver SHALL resolve the programme via its BBC Sounds brand (`/sounds/brand/<programme_id>`) on Tier 3 — the `/programmes` JSON brand-to-latest-episode lookup — and Tier 2 MediaSelector, instead of failing with `tier_exhausted` (or, for a missing feed, 404 `unknown_entity`). These are the only Tier 1 failures that fall back; every other Tier 1 failure keeps the no-fallback behaviour. The fallback SHALL NOT be taken when the request names an `episode_pid`: the brand's latest episode is not the episode that was asked for, so a pid-specific play (a cold resume, an episode-selector pick) keeps its pre-existing outcome — 422 `tier_exhausted` for an empty feed, 404 `unknown_entity` for a missing one — and nothing plays. The fallback SHALL NOT start the browser: a brand-lookup miss fails the turn with `tier_exhausted` whose `tried` lists both the `tier1` and `tier3` attempts.

#### Scenario: Empty feed plays the latest brand episode

- **WHEN** the chosen candidate carries `source: "tier1"` and its RSS feed has zero items
- **THEN** the `resolver.tier1` span records `outcome = "miss"`, `miss_reason = "empty_feed"`
- **AND** a `resolver.tier3` span follows with `vpid_source = "programmes_json"`, then a `resolver.tier2` span
- **AND** the response plays the brand's latest available episode with no response-shape change

#### Scenario: Other Tier 1 failures are unchanged

- **WHEN** the chosen `tier1` candidate fails for any reason other than `empty_feed` or `not_found`
- **THEN** the resolver responds as before (`tier_exhausted` with `tried: [{tier: "tier1", ...}]`, or 404 `unknown_entity` for an unknown `episode_pid`) and does not attempt Tier 3

#### Scenario: A pid-specific play does not fall back to the latest episode

- **WHEN** the chosen `tier1` candidate is played with an `episode_pid`
- **AND** its RSS feed is empty or missing
- **THEN** the response is 422 `tier_exhausted` (empty feed) or 404 `unknown_entity` (missing feed), exactly as before this requirement
- **AND** no `/programmes` brand lookup is made and nothing plays

#### Scenario: Brand lookup also misses

- **WHEN** the feed is empty and the `/programmes` brand lookup yields no playable episode
- **THEN** the response is HTTP 422 `tier_exhausted` with `tried` listing `tier1` then `tier3`
- **AND** no browser extraction is attempted

## MODIFIED Requirements

### Requirement: Tier ordering by content type

The resolver SHALL try tiers in order of simplicity for each content type. For on-demand audio, "simplest first" is implemented as a parallel Tier 1 + Tier 3 search whose merged candidate set feeds the orchestrator's on-demand ranker — with a short-circuit when Tier 1 alone produces a deterministic-clear hit.

#### Scenario: Live radio tier order uses URL-producing Tier 2 first

- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "..." }`
- **THEN** the resolver tries Tier 2 live-radio resolution first
- **AND** Tier 2 produces a streamable BBC live HLS (`.m3u8`) manifest URL for the canonical BBC station ID, taken from MediaSelector (HLS preferred over DASH) or, when MediaSelector answers `selectionunavailable` or is skipped, the deterministic manifest URL derived from the station ID (UK feed, or the international feed when the egress is not UK-eligible)
- **AND** there is no Tier 3 browser fallback for live radio: Tier 3 is skipped with the reason `live_radio_no_tier3`, and if Tier 2 cannot produce a usable URL the resolver returns `tier_exhausted` (HTTP 422) with the Tier 2 failure recorded in `tried`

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
- **AND** the Tier 1 leg returns exactly one cached candidate whose canonical score (see "Single canonical candidate scorer") against the heard query is at or above the `HIGH_CONFIDENCE` threshold (a raw programme-ID query counts as 1.0)
- **THEN** the resolver returns the single Tier 1 candidate without waiting for the Tier 3 leg
- **AND** logs `rank_path_pre: "catalog_short_circuit"` and `short_circuited_tier3: true` together with the chosen `programme_id`
- **AND** any in-flight Tier 3 work SHALL be cancelled or otherwise prevented from holding the response

#### Scenario: Chosen candidate plays via the carried tier

- **WHEN** the orchestrator selects a candidate from the merged list and asks the resolver to play it
- **AND** the chosen candidate carries `source: "tier1"`
- **THEN** the resolver plays the candidate via the Tier 1 RSS path (most recent enclosure, no MediaSelector)
- **AND** does NOT call MediaSelector for that candidate
- **AND** the only exception is a Tier 1 feed that is empty or missing on a request without an `episode_pid`, which falls back to the programme's Sounds brand on Tier 3 (see "Empty or missing Tier 1 feed falls back to the Sounds brand"); every other Tier 1 failure has no post-hoc fallback
- **WHEN** the chosen candidate carries `source: "tier3"`
- **THEN** the resolver obtains a VPID for the candidate — from the `/programmes` JSON API for a brand candidate (see "Brand candidates resolve to a playable episode without a browser"), otherwise by extracting it from the candidate's programme page — and uses Tier 2 MediaSelector to obtain a playable stream URL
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
- **AND** the one exception is a catalog-listed `tier1` candidate whose RSS feed is empty or missing on a request without an `episode_pid`: the feed's absence is not proof the programme is unavailable, so it falls back to the programme's Sounds brand (see "Empty or missing Tier 1 feed falls back to the Sounds brand")

#### Scenario: Low-confidence on-demand match is treated as not-found

- **WHEN** the orchestrator's on-demand candidate ranking, applied to the merged Tier 1 + Tier 3 candidate list, yields no playable choice — specifically the candidate list is empty, OR the LLM ranking returns `{ "index": null }` or a malformed/out-of-range response, OR (when Ollama is unreachable) no candidate scores above `MIN_PLAUSIBLE`
- **THEN** the orchestrator surfaces the result as HTTP 404 with `error.kind: "unknown_entity"`
- **AND** does NOT play any candidate as a "best guess"
- **AND** the deterministic token-overlap score alone SHALL NOT cause this outcome for a non-empty candidate set: a populated set in which nothing clears `MIN_PLAUSIBLE` is sent to the LLM ranker, not refused outright
- **AND** the rank decision appears in orchestrator logs as one of `rank_path: "low_confidence"` (empty list), `"llm_none"` (LLM returned null), `"llm_invalid"` (malformed/out-of-range LLM response), `"fallback_low_confidence"` (Ollama unreachable with nothing plausible), or `"fallback_no_opinion"` (Ollama unreachable with something plausible — the rename of `"fallback_deterministic"`, which SHALL NOT appear)
- **AND** an offered confirmation is not a refusal: the turn that offers it answers HTTP 200 with the follow-up window open, and its rank line keeps the `rank_path` of the path that selected the candidate — so a phonetic confirmation on an LLM pick still reads `rank_path: "llm_ranked"` — and is distinguished by its `confirm_trigger` attribute, because the ranker's health is not what is in question on that turn. When the window closes unanswered nothing is played and no further response or rank line is produced; a reply arriving after expiry is handled as an ordinary utterance, because the window is gone; HTTP 200 with `follow_up: "expired"` is returned only when the window expires while a reply to it is being resolved

#### Scenario: All tiers exhausted

- **WHEN** all applicable tiers have been tried and failed
- **THEN** the resolver reports HTTP 422 with `error.kind: "tier_exhausted"` and a `tried` array enumerating each tier and its failure reason

### Requirement: Brand candidates resolve to a playable episode without a browser

A BBC brand PID is a catalogue node, not a playable address: `https://www.bbc.co.uk/sounds/brand/<pid>` does not reliably render a page the VPID extractor can read (measured 2026-07-27: 1 success in 10 attempts across news strands, documentaries and archive comedy, with a UK-eligible session and a warm browser). Before falling back to browser VPID extraction, the resolver SHALL therefore attempt to resolve a Tier 3 candidate whose href is `/sounds/brand/<pid>` to a playable VPID using the BBC `/programmes` JSON API, which requires no browser and no authentication.

The resolution SHALL be performed at play time, not at catalog-build time: episodes churn daily and carry an `available_until`, so a child PID captured at build time is stale within a day.

The steps are: `GET /programmes/<brand-pid>/episodes/last.json` for the most recent broadcast's child programme, then `GET /programmes/<child-pid>/playlist.json` for its default available version, whose pid is the VPID. A child SHALL be treated as unplayable when the brand response carries `is_available_mediaset_pc_sd: false`, when `available_until` is present and in the past, or when the playlist response carries a null `defaultAvailableVersion`. An absent or null `available_until` SHALL NOT by itself mark a child unplayable — BBC omits it for entries with no expiry.

`episodes/last.json` returns the most recent *broadcast*, so it cannot answer for podcast-native and online-only brands, which were never broadcast and return an empty `broadcasts` list while holding perfectly playable children (measured over a 300-brand sample, 2026-07-28: this accounts for 82 of 104 failures, and the whole path succeeds only 65.3% of the time without a fallback). When and only when the `last.json` step fails to name a usable playable child — for any reason, including a non-200 response, a timeout, a transport failure, an unparseable body, an empty `broadcasts` list, or a child failing the playability gate — the resolver SHALL fall back to `GET /programmes/<brand-pid>/children.json` and select from that list. A failure *after* a usable child has been named, i.e. of the `playlist.json` step, SHALL NOT trigger the fallback: that child is already the right answer, and a downstream failure is not a reason to choose a different one. Adding the fallback raises the measured success rate to 95.7%.

Among the children, the resolver SHALL apply the same playability gate and then select the one with the greatest recency signal, where a child's signal is the first parseable value of `available_until`, then `actual_start`, then `first_broadcast_date`. When no playable child yields any parseable signal, the resolver SHALL select the first in document order — an arbitrary choice, not a newest-episode guarantee, because `children.json` is ordered reverse-alphabetically by title rather than by recency.

The resolver SHALL request only the first page of `children.json`. The endpoint honours no sort parameter, and brands exist with thousands of children across dozens of pages; walking them on a play turn is not acceptable latency. The accepted consequence is that for a brand whose children exceed one page (measured: roughly 20 of 91 recoverable brands) the selection is the best of an arbitrary alphabetical slice — a playable episode, but not necessarily the newest.

Every failure of this path — a non-200 response, a timeout, an unparseable body, an unplayable child, no playable children — SHALL fall through to the existing browser VPID extraction rather than failing the turn. The path SHALL NOT be attempted for candidates carrying `source: "tier1"` or for non-brand hrefs, whose behaviour is unchanged — except as the Tier 1 empty-or-missing-feed fallback (see "Empty or missing Tier 1 feed falls back to the Sounds brand"), where the path is attempted for the candidate's brand and a failure of it fails the turn with `tier_exhausted` instead of falling through to the browser.

Because the miss path is now up to three requests in series before the browser fallback begins, the per-request timeout SHALL be chosen so that the total wasted time on a reachable-but-hung Programmes API stays bounded and stated explicitly wherever it is configured.

Because this path needs no browser, the resolver SHALL NOT require browser readiness before attempting it; browser readiness is checked only where the browser is actually used, i.e. on fall-through to VPID extraction. UK-egress (VPN) readiness is still required, as Tier 2 MediaSelector needs it either way.

#### Scenario: A brand candidate plays via the JSON path with no browser call

- **WHEN** the orchestrator submits a candidate with `source: "tier3"` and href `/sounds/brand/b006qskw`
- **AND** `/programmes/b006qskw/episodes/last.json` returns an available audio child
- **AND** that child's `playlist.json` carries a non-null `defaultAvailableVersion`
- **THEN** the resolver uses that version's pid as the VPID and calls Tier 2 MediaSelector with it
- **AND** no browser page is requested and no VPID extraction is performed
- **AND** the resolved content keeps the brand's `programme_id`

#### Scenario: A brand with no broadcasts resolves via the children list

- **WHEN** `/programmes/<brand>/episodes/last.json` returns a non-200 response, a transport failure or timeout, an empty `broadcasts` list, or a child failing the playability gate
- **THEN** the resolver requests `/programmes/<brand>/children.json`
- **AND** selects the playable child with the greatest recency signal, preferring `available_until`, then `actual_start`, then `first_broadcast_date`
- **AND** proceeds to that child's `playlist.json` exactly as it would for a `last.json` child
- **AND** requests only the first page of children

#### Scenario: A downstream playlist failure does not re-select a different child

- **WHEN** `episodes/last.json` names a playable child
- **AND** that child's `playlist.json` returns a non-200 response or a null `defaultAvailableVersion`
- **THEN** the resolver does NOT request `children.json`
- **AND** falls through to browser VPID extraction

#### Scenario: No playable child anywhere falls through to the browser

- **WHEN** neither `episodes/last.json` nor `children.json` yields a playable child, or either request fails
- **THEN** the resolver falls through to browser VPID extraction for the brand href exactly as before
- **AND** the turn is not failed on account of the JSON attempt

#### Scenario: A child with no expiry date is still playable

- **WHEN** the brand's latest child carries `is_available_mediaset_pc_sd: true` and no `available_until`
- **THEN** the child is treated as playable
- **AND** the resolver proceeds to fetch its playlist

#### Scenario: Non-brand candidates are untouched

- **WHEN** the chosen candidate's href is `/sounds/play/<pid>` or `/sounds/series/<pid>`, or the candidate carries `source: "tier1"` and its Tier 1 RSS resolution does not fail with an empty or missing feed
- **THEN** no `/programmes` request is issued
- **AND** resolution proceeds exactly as it does today

#### Scenario: The tier3 span records how the VPID was obtained

- **WHEN** a brand candidate resolves via the `/programmes` JSON path
- **THEN** the resolver still emits exactly one `resolver.tier3` span with `outcome: "win"`
- **AND** that span carries `vpid_source: "programmes_json"`
- **WHEN** the VPID instead comes from browser extraction
- **THEN** the `resolver.tier3` span carries `vpid_source: "browser"`
