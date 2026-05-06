## MODIFIED Requirements

### Requirement: Tier ordering by content type

The resolver SHALL try tiers in order of simplicity for each content type. For on-demand audio, "simplest first" is implemented as a parallel Tier 1 + Tier 3 search whose merged candidate set feeds the orchestrator's on-demand ranker — with a short-circuit when Tier 1 alone produces a deterministic-clear hit, AND with a parallel RSS probe at merge time that promotes Tier 3 brand candidates whose programme has a public RSS feed.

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

#### Scenario: Tier 3 brand candidates with RSS feeds are promoted to Tier 1 at merge

- **WHEN** the merged path's Tier 3 leg returns one or more candidates whose `href` matches `/sounds/brand/<programme_id>`
- **AND** those candidates' `programme_id` is not already present in the Tier 1 leg's results
- **THEN** the resolver SHALL probe `https://podcasts.files.bbci.co.uk/<programme_id>.rss` in parallel for each such candidate, with a short timeout (≤5 seconds)
- **AND** for each candidate whose probe returns HTTP 200, rewrite `source` from `tier3` to `tier1`
- **AND** for each candidate whose probe returns non-200, leave `source` as `tier3` (the new MediaSelector path will serve it)
- **AND** record `tier3_brands_probed` and `tier3_brands_promoted` counts in the structured log line for the audio request
- **AND** SHALL NOT issue probes for `/sounds/play/<vpid>` or `/sounds/series/<id>` candidates (RSS doesn't apply at those granularities)

#### Scenario: Chosen candidate plays via the carried tier with no post-hoc fallback

- **WHEN** the orchestrator selects a candidate from the merged list and asks the resolver to play it
- **AND** the chosen candidate carries `source: "tier1"`
- **THEN** the resolver plays the candidate via the Tier 1 RSS path (most recent enclosure, no MediaSelector)
- **AND** does NOT call MediaSelector for that candidate
- **WHEN** the chosen candidate carries `source: "tier3"`
- **THEN** the resolver navigates the candidate's play page, extracts the `playable_item` VPID (which differs from the URL slug VPID — see "VPID extraction strategy" below), and uses Tier 2 MediaSelector with the `pc/cvid` URL shape to obtain a playable stream URL
- **AND** the resolver does NOT silently re-attempt Tier 1 RSS if MediaSelector returns an error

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

#### Scenario: PM and other no-RSS brands play end-to-end

- **WHEN** the user utters "play PM" (or "play today", "play more or less", "play from our own correspondent", "play the rest is history")
- **AND** the orchestrator's ranker selects the brand
- **AND** the resolver navigates `/sounds/brand/<brand_id>`, picks the latest play page, and extracts the `playable_item` VPID
- **THEN** the resolver SHALL call MediaSelector with the pc/cvid shape and receive a 200 with playable connections
- **AND** mpv SHALL play the resulting HLS stream
- **AND** the user SHALL hear audio from speakers

#### Scenario: VPID extraction differentiates page slug from playable VPID

- **WHEN** the resolver extracts a VPID from a play page (`/sounds/play/<page_vpid>`)
- **THEN** it SHALL extract the `playable_item` VPID embedded in the page's JSON (the `media_vpid`), NOT the URL slug
- **AND** the `media_vpid` is what gets sent to MediaSelector in the `cvid/urn:bbc:pips:pid:` segment
- **AND** the resolver code SHALL include a comment documenting that `page_vpid` and `media_vpid` are different and only `media_vpid` is valid in MediaSelector

## ADDED Requirements

### Requirement: MediaSelector failures emit structured observability

When MediaSelector returns a non-success response (any body containing a top-level `result` field instead of `media`), the resolver SHALL log a structured warn-level event including `mediaset`, `vpid`, `bbc_result`, `request_url`, and `duration_ms`. The same fields SHALL appear in the `tried` array entry on a `tier_exhausted` error response so callers can debug from response bodies alone.

#### Scenario: selectionunavailable surfaces the mediaset and BBC result

- **WHEN** MediaSelector returns `{"result": "selectionunavailable", ...}` for a request
- **THEN** the resolver logs at warn level with fields including `mediaset` (e.g. `"pc"`), `vpid` (the queried VPID), `bbc_result` (`"selectionunavailable"`), `request_url`, and `duration_ms`
- **AND** if this failure is the last attempt and the request fails overall, the response's `tried[].reason` field for the relevant tier includes the same information in a human-readable form (e.g. `"MediaSelector(mediaset=pc,result=selectionunavailable) for vpid=m002vycq"`)

#### Scenario: tokeninvalid (or any other BBC result code) is logged with the same shape

- **WHEN** MediaSelector returns a non-`selectionunavailable` result code (`tokeninvalid`, `notavailableinjurisdiction`, etc.)
- **THEN** the same structured log fields SHALL be emitted (the `bbc_result` field captures whichever code BBC returned)
- **AND** future BBC API behaviour changes are observable from operator logs without re-running the discovery process from scratch
