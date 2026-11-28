# content-resolution

## Purpose
Select the simplest content tier that can fulfil a playback request, falling back to more complex tiers on failure.

## Requirements

### Requirement: Single canonical candidate scorer

The resolver SHALL own the single deterministic scorer used everywhere a
candidate title is compared against a heard query: the Tier 1 pass, the
deterministic-clear short-circuit gate, the merged-list sort, the
`POST /resolve { kind: "on_demand" }` debug path, and — via scores carried on
the candidate payload — the orchestrator's threshold decisions. No other
component SHALL implement or duplicate title scoring against a heard query, except the orchestrator's topic-phrase episode scorer (`skills/episode_topic.rs`), which scores a programme's episode listing and never resolver candidates; the stop-word list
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
- **THEN** no production path re-scores a candidate returned by `POST /resolve/candidates` or re-normalises the query to rank those candidates; the orchestrator's threshold logic consumes the `score` field carried on each candidate
- **AND** the only title scorer in the orchestrator is the topic-phrase episode scorer (`skills/episode_topic.rs`, see the `episode-navigation` requirement "A topic phrase picks the best-matching episode"), which scores entries of a programme's episode listing, never resolver candidates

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

#### Scenario: Chosen candidate plays via the carried tier with no post-hoc fallback

- **WHEN** the orchestrator selects a candidate from the merged list and asks the resolver to play it
- **AND** the chosen candidate carries `source: "tier1"`
- **THEN** the resolver plays the candidate via the Tier 1 RSS path (most recent enclosure, no MediaSelector)
- **AND** does NOT call MediaSelector for that candidate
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

### Requirement: Resolver validates VPN before Tier 2 API access
The resolver SHALL check VPN readiness before performing Tier 2 BBC API requests. Because the resolver lives inside Gluetun's `bbc` netns, the check is introspective (an in-netns geo-IP probe cached for ~10s) rather than a cross-service `/health` call. The orchestrator SHALL NOT make a VPN pre-flight before calling the resolver; the resolver surfaces the state via typed error responses.

#### Scenario: VPN is available, Tier 2 API request proceeds
- **WHEN** the resolver receives a request requiring Tier 2 (BBC API access required)
- **AND** the in-netns geo-IP probe confirms `GB`
- **THEN** the resolver performs the MediaSelector call directly from inside `bbc`
- **AND** the response is processed assuming UK geographic access

#### Scenario: VPN is not available, live radio degrades to the international feed
- **WHEN** the resolver receives a live-radio request
- **AND** the in-netns readiness probe fails or reports the exit is not UK-eligible, other than a timeout covered by the transient-timeout scenario below
- **THEN** the resolver SHALL resolve the station against BBC's international (WW) simulcast feed instead of failing the request
- **AND** the returned `stream_url` SHALL be the deterministic WW manifest for that station
- **AND** the resolver SHALL NOT call MediaSelector, which answers `selectionunavailable` for most stations from a non-UK IP
- **AND** the `resolver.tier2` span SHALL carry `outcome: "win"`, `feed: "ww"` and `degraded: true`

This is a deliberate trade. The WW feed silently substitutes rights-restricted UK
content during some slots rather than returning an error, so a listener may hear
different programming than the UK feed would carry. That cost is accepted for
degraded mode only, because the alternative is that a geo-block takes down all
BBC audio — which it did on 2026-08-06.

#### Scenario: VPN is not available, on-demand is refused
- **WHEN** the resolver receives an on-demand request (Tier 2 by vpid, or Tier 3)
- **AND** the in-netns readiness probe fails or reports the exit is not UK-eligible
- **THEN** the resolver does NOT attempt the request
- **AND** returns HTTP 503 with `error.kind: "vpn_unavailable"`
- **AND** the orchestrator SHALL speak a phrase naming what degraded mode can still serve, distinct from its generic "cannot reach playback" phrase
- **AND** Tier 1 (RSS-based podcasts) remains servable, as it does not require the VPN

#### Scenario: Health check cannot be determined, Tier 2 API request is deferred
- **WHEN** the in-netns geo-IP probe times out or errors
- **AND** the request is not a live-radio request covered by the transient-timeout scenario below
- **THEN** the resolver treats VPN as unavailable
- **AND** does not attempt Tier 2 / Tier 3 paths that require it
- **AND** falls back to Tier 1 if applicable, otherwise returns HTTP 503

#### Scenario: A transient probe timeout after a recent good UK answer keeps live radio on the UK feed
- **WHEN** the resolver receives a live-radio request
- **AND** the probe timed out, the last positive UK answer is at most 10 minutes old, and fewer than 3 consecutive probes have timed out
- **THEN** the resolver SHALL resolve the deterministic UK manifest for that station
- **AND** SHALL NOT call MediaSelector for it (the tunnel just timed out, and a MediaSelector failure would pre-empt the play-failure fallback to WW)
- **AND** the `resolver.tier2` span SHALL carry `outcome: "win"`, `feed: "uk"`, `degraded: false` and `feed_basis: "timeout_recent_gb"`
- **AND** on-demand requests are unaffected: they still treat the timeout as VPN unavailable

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation (live radio, podcast, on-demand) to the resolver over its canonical surface: `POST /resolve/candidates` and `POST /resolve/chosen` for resolution, `POST /play` and `POST /play/chosen` for resolve-and-play (specified in `content-resolution-service`). The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, Tier 3 browser-driving code, BBC ID cookies, or tier-selection logic, and SHALL NOT post `content_ref` bodies to `POST /resolve` on any user-facing path. The orchestrator's job in the resolution pipeline is to translate tool inputs into the resolver's request shapes, post them, rank the returned candidates and reach the play/ask/refuse verdict (see "On-demand candidate extraction and ranking" and "On-demand resolution produces one verdict, and confirms the no-opinion paths"), and translate the resolver's responses into the MCP envelope.

#### Scenario: Orchestrator has no resolution-tier code

- **WHEN** an operator inspects `crates/radiobox-orchestrator/src/`
- **THEN** there are no `tier1_rss.rs`, `tier2_api.rs`, or `tier3_browser.rs` files in production paths
- **AND** the orchestrator's resolution code is an HTTP client under `resolve/` targeting `${RESOLVER_URL}/resolve/candidates`, `/resolve/chosen`, `/play` and `/play/chosen` — not `${RESOLVER_URL}/resolve`

#### Scenario: MCP envelope shape is unchanged

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `POST /play`
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` with the same fields the slice-5 contract test asserts

#### Scenario: Resolver-unreachable surfaces as a typed error

- **WHEN** the orchestrator's HTTP call to the resolver times out, connect-refuses, or returns a non-2xx response
- **THEN** a connection-level failure is reported in the orchestrator's MCP envelope as `ok: false` with `error.kind: "resolver_unreachable"` (HTTP 503)
- **AND** a non-2xx whose body matches the documented error schema has its typed error (`unknown_entity`, `tier_exhausted`, `vpn_unavailable`, `browser_unavailable`, `upstream_bad`, `validation`) mapped into the corresponding MCP envelope kind
- **AND** a non-2xx whose body does not match the schema is mapped by its status: 401, 403 and 404 as `unknown_entity` (HTTP 404); 422 and 502 as `resolve_failed` (HTTP 502); any other status as `resolver_unreachable` (HTTP 503)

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

### Requirement: Resolver logs catalog short-circuit observability

The resolver SHALL log structured observability data for every on-demand `kind: "audio"` request so the team can measure how often the curated catalog short-circuit fires versus how often the merged Tier 1 + Tier 3 path runs to completion. This data is the input for future decisions about retiring or reshaping the curated catalog.

The merged-path log line SHALL additionally carry a `programmes_index_count`, counting the candidates contributed by the supplementary programmes index. That count SHALL be reported separately from both `tier1_count` and `tier3_count`, and folded into neither: `tier1_count` means "resolved by parsing an RSS feed", which these feedless entries never are, and `tier3_count` means "returned by the browser search", which they are not either. Keeping it separate is what makes the two existing counts still answer the questions they were added for — whether the curated catalog earns its keep, and how much the browser search contributes.

#### Scenario: Short-circuit log line on a curated-catalog hit

- **WHEN** the resolver short-circuits Tier 3 because Tier 1 produced a deterministic-clear hit
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "catalog_short_circuit"`, `tier1_count`, `short_circuited_tier3: true`, and the chosen `programme_id`

#### Scenario: Merged-path log line when the catalog does not win outright

- **WHEN** the resolver runs the merged path to completion (no short-circuit)
- **THEN** the resolver emits one structured log line including at least `rank_path_pre: "merged"`, `tier1_count`, `tier3_count`, `merged_count`, and `short_circuited_tier3: false`

#### Scenario: Programmes-index contributions are counted separately

- **WHEN** the merged path emits candidates drawn from the supplementary programmes index
- **THEN** the log line reports them in `programmes_index_count`
- **AND** `tier1_count` is unchanged by their presence
- **AND** a short-circuited request reports `programmes_index_count` of 0, because the index can never trigger the short-circuit

### Requirement: Non-RSS brand playback is evidence-based

The content-resolution capability SHALL support a diagnostic path that determines, via live probes against the deployed BBC session and MediaSelector, whether on-demand brand candidates without an RSS feed can be played by header-authenticated MediaSelector ("clean option C") or must fall back to browser-driven playback ("option B"). The evidence SHALL be captured from the running VM browser session and from `curl` probes inside the `bbc` netns, not inferred from documentation alone.

#### Scenario: Diagnose the JS auth surface of the authenticated BBC session

- **WHEN** the operator runs `POST /evaluate` against the deployed resolver with a script that returns the keys and truncated values of `localStorage`, `sessionStorage`, and `document.cookie` from a logged-in BBC Sounds page
- **THEN** the evidence captured in this change's `design.md` SHALL identify whether the session carries a Bearer-shaped token, a JWT, or only opaque session cookies
- **AND** SHALL list the candidate token keys by name and shape so a follow-on change can extract them server-side without re-running the discovery

#### Scenario: Capture MediaSelector's wire-level auth header from the BBC web player

- **WHEN** the operator instruments `window.fetch` via `/evaluate` to log MediaSelector calls, then `/navigate`s to a non-RSS brand's latest play page (e.g. PM, `b006qskw`)
- **THEN** the captured headers in `design.md` SHALL distinguish among: `Authorization: Bearer <X>`, custom header(s), or pure cookie-based auth
- **AND** SHALL record whether the player's MediaSelector call succeeds anonymously (i.e. no auth surface needed for some mediasets)

#### Scenario: Replay MediaSelector outside the browser, no cookies attached

- **WHEN** the operator `curl`s MediaSelector from the `bbc` netns with the discovered authorization header set and no cookies
- **THEN** the response captured in `design.md` SHALL be one of: a JSON body containing `media[].connection[].href` (success — option C is reachable), `selectionunavailable` (failure — option C ruled out at the auth layer), or 4xx (failure — header shape rejected)
- **AND** the operator SHALL repeat the call with at least one alternative mediaset (e.g. `audio-nondrm-download`) to determine whether an unauthenticated mediaset exists for the test VPID

#### Scenario: Validate mpv plays the resulting URL without a cookie jar

- **WHEN** the operator runs `mpv --no-config --really-quiet --length=5 "<url>"` against the manifest URL returned by MediaSelector in the previous scenario
- **THEN** the result captured in `design.md` SHALL be one of: 5 seconds of audio (option C is "clean" — ship it), HTTP 403 from segments (option C requires cookies — ruled out, ship option B), or other failure (recorded with stderr for follow-up triage)
- **AND** the design doc SHALL explicitly note that "option C only ships if mpv plays the URL with no cookies" — the operator's prior burn from cookie-jar approaches in mpv is the bar this spike must clear

### Requirement: Non-RSS brand playback decision is captured

The content-resolution capability SHALL declare which playback path serves brand candidates whose programme has no RSS feed AND whose latest-episode VPID returns `selectionunavailable` from anonymous MediaSelector when called with the legacy `apple-ipad-hls/vpid/<id>` shape. The decision SHALL be made before any implementation work starts on the follow-on change, and the design doc SHALL identify which gate of the decision tree was the deciding signal.

#### Scenario: Spike recorded the chosen option as "D — switch to pc/cvid mediaset shape"

- **WHEN** the spike's probes have run and outcomes are captured in `design.md`
- **THEN** the design doc SHALL identify "option D" (use `mediaset/pc` + `cvid/urn:bbc:pips:pid:<vpid>` anonymously) as the chosen path, distinct from the originally framed options B (browser-playback fallback) and C (header-auth MediaSelector)
- **AND** SHALL cite the deciding probe outcome (probe 3b returning HTTP 200 with signed URLs anonymously, and probe 4 confirming mpv plays the URL with no cookies)
- **AND** SHALL note that option C as originally framed (`Authorization: Bearer <X>`) was tried and rejected by MediaSelector for every captured token (`tokeninvalid`) — the win is the URL shape, not the token

#### Scenario: Follow-on change is named in the spike's design doc

- **WHEN** the spike's decision is recorded
- **THEN** `design.md` SHALL name the follow-on OpenSpec change (proposed name: `audio-mediaselector-pc-cvid-shape`)
- **AND** the follow-on change's expected scope SHALL include: (a) switching `resolveOnDemand` in `resolver/src/tiers/tier2MediaSelector.ts` from `apple-ipad-hls/vpid` to `pc/cvid/urn:bbc:pips:pid` shape; (b) the RSS-promote-at-merge step (option A) for Tier 3 brand candidates whose `<id>.rss` is 200; (c) eval cases for non-RSS brands ("play PM", "play today", "play more or less", "play the kitchen cabinet") asserting successful playback against UTM
- **AND** the follow-on change SHALL NOT carry browser-playback fallback (option B) or header-auth (option C as originally framed) — both are subsumed by option D

### Requirement: Resolver MediaSelector shape for on-demand audio is the pc/cvid form

The resolver's on-demand MediaSelector call SHALL use the `mediaset/pc` + `cvid/urn:bbc:pips:pid:<vpid>` URL shape rather than the legacy `mediaset/apple-ipad-hls/vpid/<vpid>` shape. The pc/cvid shape returns signed time-limited URLs anonymously to UK-eligible IPs, eliminating the historical `selectionunavailable` failure mode for brand episode VPIDs.

#### Scenario: Resolver calls MediaSelector with pc/cvid for on-demand

- **WHEN** the resolver resolves an on-demand candidate's VPID against MediaSelector
- **THEN** the request URL SHALL be of the form `https://open.live.bbc.co.uk/mediaselector/6/select/version/3.0/mediaset/pc/cvid/urn:bbc:pips:pid:<vpid>/format/json/cors/1`
- **AND** the request SHALL be sent without an `Authorization` header
- **AND** the request SHALL be sent without cookies (the resolver's call is server-side; cookies are not needed and would be ignored by this endpoint)
- **AND** the response's `media[].connection[].href` URLs SHALL be signed (Akamai `__gda__` query param or Cloudfront `Expires`/`Signature`/`Key-Pair-Id`) and time-limited (`authExpires` ~hours)

#### Scenario: mpv plays the signed URL without cookies or headers

- **WHEN** the resolver passes a `connection.href` from the pc/cvid response to mpv
- **THEN** mpv SHALL play the URL with no `--cookies` flag, no `Authorization` header, and no other auth-bearing config
- **AND** the resolver's cookie jar SHALL NOT be passed to mpv (this is load-bearing for avoiding past mpv-cookie-jar pain)

#### Scenario: Geo gating is enforced by the bbc netns, not by the URL request

- **WHEN** mpv fetches the signed URL from inside the resolver container
- **AND** the container is in the `bbc` netns (UK-eligible egress via Gluetun)
- **THEN** the manifest fetch SHALL succeed with HTTP 200
- **WHEN** the same URL is fetched from a non-UK IP
- **THEN** Akamai SHALL return HTTP 403 (this is the existing geo enforcement, unchanged)

### Requirement: Resolver emits tier cascade spans uniformly across all entry points

The resolver SHALL emit one `resolver.tier1`, one `resolver.tier2`, and one `resolver.tier3` span for every cascade entry, regardless of which HTTP endpoint initiated it (`POST /resolve`, `POST /resolve/chosen`, `POST /resolve/candidates`, `POST /play`). Each span SHALL carry an `outcome` attribute equal to `"win"`, `"miss"`, or `"skip"`. Skipped spans SHALL additionally carry a `skip_reason` attribute identifying why the tier was bypassed (for example `"live_radio"` when Tier 1 is skipped for a live-radio request, `"tier1_path"` when Tier 2/3 are skipped because Tier 1 succeeded, `"vpn_unavailable"` when Tier 3 / on-demand Tier 2 are skipped because VPN is not UK).

For live-radio requests the `resolver.tier2` span SHALL additionally carry `feed` (`"uk"` or `"ww"`) and `degraded` (boolean). `skip_reason: "vpn_unavailable"` SHALL NOT appear on a live-radio `resolver.tier2` span, because a non-UK exit now degrades to the WW feed rather than skipping the tier. `degraded: true` is the only machine-readable trace that a turn was served from the international feed — the box stays silent about it to the listener — so operator alerting on geo-blocking SHALL key off this attribute.

This requirement fixes the prior implicit behaviour where `POST /play` emitted these spans but `POST /resolve*` did not, leaving the latter endpoints invisible in tracing.

#### Scenario: Live-radio resolve emits all three tier spans

- **WHEN** the resolver receives `POST /resolve { kind: "live_radio", name: "Radio 4" }`
- **AND** Tier 2 succeeds with a deterministic DASH URL
- **THEN** the resolver emits exactly one `resolver.tier1` span with `outcome: "skip"` and `skip_reason: "live_radio"`
- **AND** exactly one `resolver.tier2` span with `outcome: "win"`
- **AND** exactly one `resolver.tier3` span with `outcome: "skip"` and `skip_reason: "live_radio_no_tier3"`

#### Scenario: Candidate-list endpoint emits cascade spans for the search step

- **WHEN** the resolver receives `POST /resolve/candidates { name: "Desert Island Discs" }`
- **THEN** the resolver emits exactly one `resolver.tier1` span: `outcome: "win"` if the merged-search result includes at least one Tier 1 candidate, otherwise `outcome: "miss"`
- **AND** exactly one `resolver.tier3` span: `outcome: "skip"` with `skip_reason: "catalog_short_circuit"` when Tier 3 was bypassed by the deterministic-clear short-circuit; `outcome: "win"` if Tier 3 returned at least one candidate; otherwise `outcome: "miss"`
- **AND** exactly one `resolver.tier2` span with `outcome: "skip"` and `skip_reason: "search_only"` because the candidate-list path never calls MediaSelector

#### Scenario: Tier 3 candidate failure emits a tier_exhausted-traceable span sequence

- **WHEN** the orchestrator submits a Tier 3 candidate via `POST /resolve/chosen`
- **AND** the VPID extraction succeeds but Tier 2 MediaSelector returns `selectionunavailable`
- **THEN** the resolver emits `resolver.tier1` with `outcome: "skip"` and `skip_reason: "tier3_candidate"`
- **AND** `resolver.tier3` with `outcome: "win"` (VPID extracted)
- **AND** `resolver.tier2` with `outcome: "miss"`
- **AND** the response is HTTP 422 with `error.kind: "tier_exhausted"`

### Requirement: Resolver exposes a single in-process module owning the cascade

The resolver service SHALL implement its tier cascade as a single in-process module with a small interface (`resolveContent(query)` plus `searchAudio(name)`) consumed by every cascade-using route handler. Route handlers SHALL NOT re-implement tier ordering, VPN gating, browser readiness gating, candidate scoring, or MediaSelector dispatch — they SHALL delegate to the module and format the response.

This requirement reflects the structural deepening that brings the implementation into alignment with the existing tier-cascade vocabulary used throughout this spec.

#### Scenario: Both /play and /resolve invoke the same cascade

- **WHEN** `POST /play { kind: "audio", name: "Desert Island Discs" }` and `POST /resolve { kind: "audio", name: "Desert Island Discs" }` are issued against the same resolver instance with the same warm catalog
- **THEN** both requests pass through the identical cascade implementation
- **AND** both emit byte-identical `resolver.tier*` span sequences (up to the playback-specific outer spans wrapping `/play`)
- **AND** any disagreement between the two paths in tier selection, candidate scoring, or fallback semantics is impossible by construction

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

### Requirement: Brand candidates resolve to a playable episode without a browser

A BBC brand PID is a catalogue node, not a playable address: `https://www.bbc.co.uk/sounds/brand/<pid>` does not reliably render a page the VPID extractor can read (measured 2026-07-27: 1 success in 10 attempts across news strands, documentaries and archive comedy, with a UK-eligible session and a warm browser). Before falling back to browser VPID extraction, the resolver SHALL therefore attempt to resolve a Tier 3 candidate whose href is `/sounds/brand/<pid>` to a playable VPID using the BBC `/programmes` JSON API, which requires no browser and no authentication.

The resolution SHALL be performed at play time, not at catalog-build time: episodes churn daily and carry an `available_until`, so a child PID captured at build time is stale within a day.

The steps are: `GET /programmes/<brand-pid>/episodes/last.json` for the most recent broadcast's child programme, then `GET /programmes/<child-pid>/playlist.json` for its default available version, whose pid is the VPID. A child SHALL be treated as unplayable when the brand response carries `is_available_mediaset_pc_sd: false`, when `available_until` is present and in the past, or when the playlist response carries a null `defaultAvailableVersion`. An absent or null `available_until` SHALL NOT by itself mark a child unplayable — BBC omits it for entries with no expiry.

`episodes/last.json` returns the most recent *broadcast*, so it cannot answer for podcast-native and online-only brands, which were never broadcast and return an empty `broadcasts` list while holding perfectly playable children (measured over a 300-brand sample, 2026-07-28: this accounts for 82 of 104 failures, and the whole path succeeds only 65.3% of the time without a fallback). When and only when the `last.json` step fails to name a usable playable child — for any reason, including a non-200 response, a timeout, a transport failure, an unparseable body, an empty `broadcasts` list, or a child failing the playability gate — the resolver SHALL fall back to `GET /programmes/<brand-pid>/children.json` and select from that list. A failure *after* a usable child has been named, i.e. of the `playlist.json` step, SHALL NOT trigger the fallback: that child is already the right answer, and a downstream failure is not a reason to choose a different one. Adding the fallback raises the measured success rate to 95.7%.

Among the children, the resolver SHALL apply the same playability gate and then select the one with the greatest recency signal, where a child's signal is the first parseable value of `available_until`, then `actual_start`, then `first_broadcast_date`. When no playable child yields any parseable signal, the resolver SHALL select the first in document order — an arbitrary choice, not a newest-episode guarantee, because `children.json` is ordered reverse-alphabetically by title rather than by recency.

The resolver SHALL request only the first page of `children.json`. The endpoint honours no sort parameter, and brands exist with thousands of children across dozens of pages; walking them on a play turn is not acceptable latency. The accepted consequence is that for a brand whose children exceed one page (measured: roughly 20 of 91 recoverable brands) the selection is the best of an arbitrary alphabetical slice — a playable episode, but not necessarily the newest.

Every failure of this path — a non-200 response, a timeout, an unparseable body, an unplayable child, no playable children — SHALL fall through to the existing browser VPID extraction rather than failing the turn. The path SHALL NOT be attempted for candidates carrying `source: "tier1"` or for non-brand hrefs, whose behaviour is unchanged.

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

- **WHEN** the chosen candidate's href is `/sounds/play/<pid>` or `/sounds/series/<pid>`, or the candidate carries `source: "tier1"`
- **THEN** no `/programmes` request is issued
- **AND** resolution proceeds exactly as it does today

#### Scenario: The tier3 span records how the VPID was obtained

- **WHEN** a brand candidate resolves via the `/programmes` JSON path
- **THEN** the resolver still emits exactly one `resolver.tier3` span with `outcome: "win"`
- **AND** that span carries `vpid_source: "programmes_json"`
- **WHEN** the VPID instead comes from browser extraction
- **THEN** the `resolver.tier3` span carries `vpid_source: "browser"`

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

### Requirement: A degraded ranker MUST NOT fail the orchestrator health response

The `ranker` block of orchestrator `GET /health` SHALL be informational only and SHALL NOT flip the overall response status. A ranker degradation is not an orchestrator liveness failure: on-demand resolution degrades to the deterministic fallback path and the orchestrator keeps serving. Because orchestrator `/health` drives the container healthcheck's kill-and-restart policy, failing the response on a degraded ranker would turn an Ollama outage into an orchestrator restart storm — strictly worse than the silent wrong-programme behaviour the probe exists to detect.

For the same reason, the health handler SHALL read the probe outcome from in-memory state only. It SHALL NOT await a probe and SHALL NOT perform network I/O of its own to populate the block, so the block cannot threaten the health endpoint's latency budget.

#### Scenario: Degraded ranker leaves the health response successful

- **WHEN** the last probe was degraded
- **AND** orchestrator `GET /health` is requested
- **THEN** the endpoint returns its normal success response
- **AND** the `ranker` block reports the degraded status and its reason
- **AND** every other health block is unaffected

### Requirement: Tool-call liveness is probed on the same schedule and surfaced on orchestrator health

The orchestrator SHALL run a synthetic tool-call liveness probe on the SAME background schedule as the ranker probe (`RADIOBOX_RANKER_PROBE_INTERVAL_SECS`, after `RADIOBOX_RANKER_PROBE_INITIAL_DELAY_SECS`), and SHALL surface its last outcome in a `tool_call` block of `GET /health` with `status` (`unknown` / `ok` / `degraded`), `last_probe_at` and, when degraded, a `reason`. The probe SHALL exercise the real tool-calling chat RPC used by scoped intent extraction (a fixed utterance and a fixed single-tool list, `think: false`), and SHALL NOT reimplement the request or dispatch the resulting command. A healthy probe is one where a tool call came back whose NAME equals the expected tool; argument values SHALL NOT be asserted. The `ranker` block and its behaviour SHALL be unaffected.

#### Scenario: A healthy tool-call probe reports ok

- **WHEN** the probe runs and the model returns a tool call named `add_to_shopping_list` for the fixed probe utterance
- **THEN** `GET /health` reports `tool_call.status` of `ok` with a `last_probe_at` timestamp and no `reason`
- **AND** an INFO log line containing `tool-call liveness probe ok` is emitted

#### Scenario: An unreachable model is distinguishable from a wrong answer

- **WHEN** the probe cannot reach the inference service
- **THEN** `GET /health` reports `tool_call.status` of `degraded` with a `reason` naming the transport failure
- **AND** the reason is distinguishable from the answered-wrong reasons below

#### Scenario: A model that answers but emits no tool call is degraded as answered-wrong

- **WHEN** the probe runs and the model replies with prose and no tool call, or with a tool call whose name is not the expected tool
- **THEN** `GET /health` reports `tool_call.status` of `degraded` with a `reason` that says the probe answered wrong and names what came back
- **AND** a WARN log line containing `tool-call liveness probe DEGRADED` is emitted

#### Scenario: A probe that has never run reads unknown, not ok

- **WHEN** `GET /health` is polled before the first probe has completed
- **THEN** `tool_call.status` is `unknown` and `last_probe_at` is null

#### Scenario: A health poll never invokes the tool-call probe

- **WHEN** `GET /health` is polled
- **THEN** no tool-calling inference request is issued by the handler
- **AND** the response reflects only the cached outcome of the last background probe

#### Scenario: A degraded tool-call probe is informational only

- **WHEN** the last tool-call probe was degraded
- **THEN** `GET /health` still returns HTTP 200 and the overall health response is not failed by the `tool_call` block
- **AND** the `ranker` block is unchanged in shape and semantics
