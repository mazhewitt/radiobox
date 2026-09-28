## MODIFIED Requirements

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
