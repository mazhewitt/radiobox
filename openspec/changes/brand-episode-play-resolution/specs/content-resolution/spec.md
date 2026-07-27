## ADDED Requirements

### Requirement: Brand candidates resolve to a playable episode without a browser

A BBC brand PID is a catalogue node, not a playable address: `https://www.bbc.co.uk/sounds/brand/<pid>` does not reliably render a page the VPID extractor can read (measured 2026-07-27: 1 success in 10 attempts across news strands, documentaries and archive comedy, with a UK-eligible session and a warm browser). Before falling back to browser VPID extraction, the resolver SHALL therefore attempt to resolve a Tier 3 candidate whose href is `/sounds/brand/<pid>` to a playable VPID using the BBC `/programmes` JSON API, which requires no browser and no authentication.

The resolution SHALL be performed at play time, not at catalog-build time: episodes churn daily and carry an `available_until`, so a child PID captured at build time is stale within a day.

The steps are: `GET /programmes/<brand-pid>/episodes/last.json` for the most recent broadcast's child programme, then `GET /programmes/<child-pid>/playlist.json` for its default available version, whose pid is the VPID. A child SHALL be treated as unplayable when the brand response carries `is_available_mediaset_pc_sd: false`, when `available_until` is present and in the past, or when the playlist response carries a null `defaultAvailableVersion`. An absent or null `available_until` SHALL NOT by itself mark a child unplayable — BBC omits it for entries with no expiry.

Every failure of this path — a non-200 response, a timeout, an unparseable body, an unplayable child — SHALL fall through to the existing browser VPID extraction rather than failing the turn. The path SHALL NOT be attempted for candidates carrying `source: "tier1"` or for non-brand hrefs, whose behaviour is unchanged.

Because this path needs no browser, the resolver SHALL NOT require browser readiness before attempting it; browser readiness is checked only where the browser is actually used, i.e. on fall-through to VPID extraction. UK-egress (VPN) readiness is still required, as Tier 2 MediaSelector needs it either way.

#### Scenario: A brand candidate plays via the JSON path with no browser call

- **WHEN** the orchestrator submits a candidate with `source: "tier3"` and href `/sounds/brand/b006qskw`
- **AND** `/programmes/b006qskw/episodes/last.json` returns an available audio child
- **AND** that child's `playlist.json` carries a non-null `defaultAvailableVersion`
- **THEN** the resolver uses that version's pid as the VPID and calls Tier 2 MediaSelector with it
- **AND** no browser page is requested and no VPID extraction is performed
- **AND** the resolved content keeps the brand's `programme_id`

#### Scenario: An unplayable or missing child falls through to the browser

- **WHEN** `/programmes/<brand>/episodes/last.json` returns a non-200 response, an empty `broadcasts` list, a child with `is_available_mediaset_pc_sd: false`, or an `available_until` in the past
- **OR** the child's `playlist.json` returns a non-200 response or a null `defaultAvailableVersion`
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
- **THEN** the resolver obtains a VPID for the candidate — from the `/programmes` JSON API for a brand candidate (see "Brand candidates resolve to a playable episode without a browser"), otherwise by extracting it from the candidate's programme page — and uses Tier 2 MediaSelector to obtain a playable stream URL
- **AND** the resolver does NOT silently re-attempt Tier 1 RSS if MediaSelector returns `selectionunavailable`
