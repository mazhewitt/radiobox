## ADDED Requirements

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
