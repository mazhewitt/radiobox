# content-resolution-service Specification

## Purpose
TBD - created by archiving change resolver-consolidation. Update Purpose after archive.

## Requirements

### Requirement: Tier ordering and fallback are owned by the resolver

The resolver SHALL implement the same tier ordering and fallback semantics that previously lived in `crates/radiobox-orchestrator/src/resolve.rs`: live radio tries Tier 2 only, with no Tier 3 fallback (a Tier 2 failure is `tier_exhausted`); podcasts try Tier 1 then fall back to Tier 3; on-demand uses Tier 3 metadata then Tier 2 media-selector. Network/proxy failures fall back to the next tier, except for live radio; definitive "not found" responses do NOT fall back. The resolver SHALL log every tier transition with a structured reason line so that orchestrator-side debugging does not require resolver shell access.

#### Scenario: Tier 2 failure for live radio does not fall back to Tier 3

- **WHEN** the resolver's Tier 2 live-radio step fails for a known station (network error, geo-block, or an unexpected MediaSelector or manifest response)
- **THEN** the resolver does NOT attempt a browser-driven Tier 3 resolution: the `resolver.tier3` span is emitted with `outcome: "skip"` and `skip_reason: "live_radio_no_tier3"`
- **AND** the response is HTTP 422 with `error.kind: "tier_exhausted"` and the Tier 2 failure reason recorded in `tried`
- **AND** the only retry is `/play`'s one-shot fallback to the international (WW) feed after a UK play chosen on the readiness-timeout rule fails

#### Scenario: Definitive "not found" does not trigger fallback

- **WHEN** the resolver receives `{ "kind": "live_radio", "name": "Station Xyzzy" }`
- **AND** the station is not in the resolver's station list
- **THEN** the response is HTTP 404 with body `{ "error": { "kind": "unknown_entity", "message": "..." } }`
- **AND** no tier is attempted and no browser search is made

#### Scenario: All tiers exhausted

- **WHEN** every applicable tier has been tried and failed for a content type the resolver supports
- **THEN** the response is HTTP 422 with body `{ "error": { "kind": "tier_exhausted", "message": "...", "tried": [{"tier":"tier1","reason":"..."},{"tier":"tier3","reason":"..."}] } }`
- **AND** each tried tier and its failure reason is enumerated in `tried`

### Requirement: VPN readiness pre-flight is internal to the resolver

The resolver SHALL gate Tier 2 and Tier 3 paths on Gluetun being connected (the resolver lives in Gluetun's netns, so this is an introspective check). The orchestrator SHALL NOT pre-flight `/health` against the resolver before calling `/resolve`; the resolver SHALL surface VPN unavailability as a typed error response.

#### Scenario: Gluetun is connected and Tier 2/3 proceeds

- **WHEN** the resolver receives a `/resolve` request requiring Tier 2 or Tier 3
- **AND** Gluetun's connectivity probe (HTTP geo-IP probe via the in-netns interface, cached for ~10s) reports `GB`
- **THEN** the resolver attempts the requested tier
- **AND** does not call back to the orchestrator for any health gate

#### Scenario: Gluetun is not connected and on-demand is blocked

- **WHEN** the resolver receives a `/resolve` request requiring on-demand Tier 2 or Tier 3
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "vpn_unavailable", "message": "..." } }`
- **AND** Tier 1 (RSS) requests are still served (they do not require VPN)

#### Scenario: Gluetun is not connected but live radio still plays

- **WHEN** the resolver receives a live-radio `/resolve` or `/play` request
- **AND** the in-netns geo-IP probe fails or returns a non-`GB` country, other than a timeout covered by the next scenario
- **THEN** the response is HTTP 200 carrying the deterministic WW manifest URL for that station
- **AND** NOT HTTP 503 — live radio does not require a UK-eligible exit

Note the readiness signal is BBC's own `X-Ip_is_uk_combined`, not geolocation:
an exit can report `detected_country: "GB"` and still be scored non-UK when BBC
classifies the address as datacentre/VPN. `connected: false` with
`detected_country: "GB"` is exactly that case and SHALL trigger degraded mode.

#### Scenario: A readiness timeout shortly after a good UK answer does not degrade live radio

- **WHEN** the resolver receives a live-radio `/resolve` or `/play` request
- **AND** the probe timed out, the last positive UK answer is at most 10 minutes old, and fewer than 3 consecutive probes have timed out
- **THEN** the response carries the UK manifest URL, not the WW one
- **AND** the readiness value itself (as `/health` and the readiness log line report it) stays `connected: false`, `reason: "check_timeout"`
- **AND** the on-demand Tier 2/3 gate is unaffected: it still requires a positive UK answer and returns `vpn_unavailable` otherwise

#### Scenario: Concurrent readiness checks share one probe

- **WHEN** several callers need readiness while the cached value is stale
- **THEN** they share a single in-flight probe rather than each starting their own

#### Scenario: Browser is unavailable and Tier 3 is blocked

- **WHEN** the resolver receives a `/resolve` request that requires Tier 3
- **AND** the resolver's CDP connection to Chromium is not reachable (browser container down, CDP bridge broken)
- **THEN** the response is HTTP 503 with body `{ "error": { "kind": "browser_unavailable", "message": "..." } }`
- **AND** the resolver's `/health` reports `browser.running: false`

### Requirement: Resolved response shape is uniform and forward-compatible

The success response from `POST /resolve` SHALL match the schema:

```json
{
  "tier": "tier1" | "tier2" | "tier3",
  "title": string,
  "stream_url": string,
  "programme_id": string | null,
  "vpid": string | null,
  "expires_at": string | null
}
```

The error response SHALL match the schema:

```json
{
  "error": {
    "kind": "unknown_entity" | "tier_exhausted" | "vpn_unavailable" | "browser_unavailable" | "upstream_bad" | "validation",
    "message": string,
    "tried": [ { "tier": "tier1"|"tier2"|"tier3", "reason": string } ] | null
  }
}
```

HTTP status SHALL track the error kind: 400 for validation, 404 for unknown_entity, 422 for tier_exhausted, 502 for upstream_bad, 503 for vpn_unavailable / browser_unavailable, 200 for success.

#### Scenario: Validation errors return HTTP 400

- **WHEN** the resolver receives a `/resolve` body that is not valid JSON, is missing `kind` or `name`, or has an unknown `kind`
- **THEN** the response is HTTP 400 with `error.kind: "validation"`
- **AND** the message names the offending field

#### Scenario: Upstream bad data returns HTTP 502

- **WHEN** MediaSelector returns a 5xx, an empty media list, or a malformed body for a request the resolver expected to succeed
- **THEN** the tier fails with `upstream_bad` (status 502) and a message that names the upstream (MediaSelector / RSS feed)
- **AND** the cascade reports the exhausted tiers: the response is HTTP 422 with `error.kind: "tier_exhausted"`, and the `tried` entry for that tier carries the upstream message

### Requirement: Orchestrator delegates all content resolution to the resolver

The orchestrator SHALL delegate every content-resolution operation to the resolver over the canonical surface: `POST /resolve/candidates` and `POST /resolve/chosen` for resolution, `POST /play` and `POST /play/chosen` for resolve-and-play, and the transport, seek, volume, zone and catalog endpoints specified in the `playback` capability. The orchestrator SHALL NOT contain Tier 1 RSS, Tier 2 MediaSelector, or browser-driving code, SHALL hold no BBC cookie material, and SHALL NOT post `content_ref` bodies to `POST /resolve` on any user-facing path. The orchestrator's `resolve` module SHALL be an HTTP client for that surface: it translates tool calls into the resolver's request shapes, posts them, and translates the responses into the MCP envelope; ranking and the play/ask/refuse verdict on the candidate list are orchestrator-side and are specified in `content-resolution`.

#### Scenario: Orchestrator has no MediaSelector, RSS, or CDP code

- **WHEN** an operator runs `git grep -n 'mediaselector\|MediaSelectorResponse\|tier1_rss\|tier3_browser' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches for production code (only test files referencing the historical names are allowed if needed for migration assertions)
- **AND** the orchestrator's `Cargo.toml` does not depend on XML/RSS-parsing crates

#### Scenario: Orchestrator MCP envelope shape is unchanged for callers

- **WHEN** an MCP client calls `POST /mcp/tools/play_live_radio { "station": "radio4", "heard_text": "..." }`
- **THEN** the orchestrator posts `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `POST /play`
- **AND** maps the resolver response into the slice-5 envelope `{ ok, tool, result, error }` exactly as before
- **AND** existing MCP contract tests pass without shape changes

#### Scenario: Orchestrator never posts a content_ref to /resolve

- **WHEN** an operator runs `git grep -n '"/resolve"\|}/resolve"' crates/radiobox-orchestrator/src/`
- **THEN** no production match issues a `POST` with a `content_ref` body
- **AND** there are no production matches

### Requirement: Resolver `/health` reports tier-level readiness

The resolver SHALL expose `GET /health` returning `{ resolver: { running, version }, vpn: { connected, detected_country, last_check }, browser: { running, reason }, session: { authenticated, email } }`. The endpoint SHALL return HTTP 200 even when individual subsystems are down. The `vpn` block SHALL be the last known readiness: `/health` SHALL NOT wait on a fresh readiness probe when a previous answer exists, and SHALL instead start a background refresh when that answer is stale. Only the first call after startup, with no answer yet, waits on the (bounded) probe. The orchestrator's MCP `/health` aggregator SHALL include this body in its `vm_service` field (or rename the field to `resolver` — orchestrator-side decision documented in design).

#### Scenario: Resolver `/health` reports the cumulative tier readiness

- **WHEN** an operator GETs `/health` on the resolver
- **THEN** the response includes `vpn.connected` (Tier 2/3 readiness), `browser.running` (Tier 3 readiness), and `session.authenticated` (exclusives readiness)
- **AND** the response is 200 even when one or more of those subsystems is down (the body describes the state)
- **AND** the response shape is byte-compatible with what the orchestrator's `/health` aggregation expects

#### Scenario: A slow readiness probe does not stall `/health`

- **WHEN** an operator or healthcheck GETs `/health` while the cached readiness is stale and the new probe is slow or hanging
- **THEN** the response returns promptly with the last known `vpn` block, in the same shape
- **AND** the probe's result appears in a later `/health` response once it lands

### Requirement: Resolver exposes a playback API as the canonical orchestrator-facing surface

The resolver SHALL expose `POST /play`, `POST /play/chosen`, `POST /pause`, `POST /unpause`, `POST /stop`, and `GET /state` as the canonical orchestrator-facing entry points for content playback. `POST /play` SHALL accept `{ "kind": "live_radio"|"audio", "name": string }` (the same body shape as the debug side door `POST /resolve`), resolve the request internally using the existing tier-ordering rules, and start audio playback by spawning mpv as a child process of the resolver. `POST /play/chosen` SHALL accept one candidate as returned by `/resolve/candidates`, plus an optional `episode_pid`, and resolve-and-play it. The orchestrator SHALL NOT call `/resolve` on the playback path; the URL never crosses the orchestrator/resolver boundary on the canonical flow.

#### Scenario: POST /play resolves and starts playback for a live-radio request

- **WHEN** the orchestrator sends `POST /play` with body `{ "kind": "live_radio", "name": "radio4" }`
- **AND** Gluetun reports `GB`
- **THEN** the resolver runs the same Tier 2/3 fallback chain `/resolve` would run for the same input
- **AND** spawns mpv with the resolved stream URL and the resolver's BBC cookie jar (when applicable)
- **AND** waits for mpv to report `idle-active=false` (playback started)
- **AND** returns HTTP 200 with body matching `{ "state": "playing", "title": <string>, "source": "tier2", "started_at": <iso8601> }`
- **AND** the response does NOT contain a `stream_url` field

#### Scenario: POST /play for a BBC Sounds exclusive uses the in-process cookie jar

- **WHEN** the resolver has a populated `bbc-storage-state.json` and the orchestrator sends `POST /play` with `{ "kind": "audio", "name": "<an exclusive programme>" }`
- **THEN** the resolver's browser context, loaded from that storage state, is used for the Tier 3 page lookup that extracts the episode's VPID
- **AND** the resolver's MediaSelector call for that VPID is made without cookies and returns an anonymous signed stream URL
- **AND** mpv is spawned with no Cookie header and no other auth-bearing config
- **AND** the response is HTTP 200 with `state: "playing"` and `source: "tier3"`
- **AND** no cookie material crosses the orchestrator/resolver boundary

#### Scenario: POST /pause and POST /stop drive the running mpv

- **WHEN** mpv is currently playing
- **AND** the orchestrator sends `POST /pause`
- **THEN** the resolver sends a `pause` command over mpv's JSON IPC socket
- **AND** the response is HTTP 200 with body `{ "state": "paused", ... }`
- **AND** a subsequent `GET /state` reports `state: "paused"`
- **WHEN** the orchestrator subsequently sends `POST /stop`
- **THEN** mpv exits, the resolver clears its child-process state
- **AND** the response is HTTP 200 with body `{ "state": "stopped", ... }`
- **AND** a subsequent `GET /state` reports `state: "idle"`

#### Scenario: GET /state reflects mpv state via JSON IPC observers

- **WHEN** an mpv child is running
- **AND** the orchestrator sends `GET /state`
- **THEN** the response is HTTP 200 with a body matching `{ "state": "playing"|"paused"|"stopped"|"loading"|"error"|"idle", "title"?: string, "mediaTime"?: number, "duration"?: number | null, "source"?: "tier1"|"tier2"|"tier3", "startedAt"?: <iso8601>, "stationId"?: string, "programme_id"?: string, "episode_pid"?: string }` — the legacy camelCase names are the shipped wire shape the orchestrator reads (`stationId`, `mediaTime`); the two identity fields added by `episode-navigation` are snake_case like every other new resolver field
- **AND** for live radio, `duration` is null (no fixed duration) and `stationId` is set
- **AND** for on-demand items, `programme_id` and `episode_pid` identify what is playing
- **AND** the values are derived from mpv property observers (`pause`, `idle-active`, `playback-time`, `duration`, `media-title`), not log scraping

#### Scenario: /play, /pause, /stop, /state do not return stream URLs

- **WHEN** the orchestrator calls any of the playback endpoints
- **THEN** no response body field contains a stream URL
- **AND** no log line emitted by the resolver for these endpoints includes a stream URL at INFO or above

### Requirement: Resolver replaces a running mpv child on a fresh /play call

The resolver SHALL maintain at most one mpv child at any time. When `POST /play` is called and a prior mpv child is still alive, the resolver SHALL kill it (SIGTERM, then SIGKILL after a 2-second grace) before spawning a new one. The user-visible state during the transition SHALL be `loading`.

#### Scenario: Switching from radio4 to radio6music kills the prior mpv

- **WHEN** mpv is currently playing radio4 and the orchestrator sends `POST /play { "kind": "live_radio", "name": "radio6music" }`
- **THEN** the prior mpv child receives SIGTERM
- **AND** the resolver waits up to 2 seconds for clean exit, then SIGKILL if needed
- **AND** a new mpv child is spawned for radio6music
- **AND** during the transition, `GET /state` may report `loading`
- **AND** after the new mpv reports `idle-active=false`, `GET /state` reports `playing` with the new title

#### Scenario: Only one mpv process exists at any moment

- **WHEN** an operator runs `pgrep -c mpv` inside the resolver container at any point during normal operation
- **THEN** the count is 0 or 1 (never higher)

### Requirement: Resolver applies an audio-output env knob to mpv

The resolver SHALL read `RADIOBOX_AUDIO_OUT` (default `alsa`) from its environment and pass its value as `--ao=<value>` to every spawned mpv. Valid values for this slice are `alsa`, `pipewire` and `null`. The provisioner SHALL set this value per environment (`pipewire` when `pipewire_enabled`, which is the Pi and the dev VM; otherwise `alsa` or `null` by host audio hardware).

#### Scenario: Dev VM uses --ao=null when configured

- **WHEN** `RADIOBOX_AUDIO_OUT=null` is set in the resolver's environment (a dev or CI guest with no audio device)
- **AND** the orchestrator sends `POST /play`
- **THEN** the resolver spawns no mpv process and moves straight to `playing`
- **AND** `GET /state` reports `state: "playing"` with the content's title and source
- **AND** `/pause`, `/unpause` and `/stop` act on that state without an mpv process
- **AND** no audio is produced

#### Scenario: Pi uses --ao=alsa for real audio output

- **WHEN** `RADIOBOX_AUDIO_OUT=alsa` is set on a Pi (slice 10) with a working ALSA device
- **AND** the orchestrator sends `POST /play`
- **THEN** the resolver spawns `mpv --ao=alsa …`
- **AND** audio plays through the device

#### Scenario: Unknown audio-out value fails fast at startup

- **WHEN** the resolver starts with `RADIOBOX_AUDIO_OUT=pulse` (a value not in the supported list for this slice)
- **THEN** the resolver process exits non-zero before binding its HTTP listener
- **AND** the error message names the supported values (`alsa`, `null`)

### Requirement: Resolver `/resolve` is a debug-only side door

The resolver SHALL retain `POST /resolve` accepting the same `content_ref` body and returning a `Resolved` body with `stream_url`. The endpoint SHALL be documented as a debug-only side door — useful for resolver-side tests and ad-hoc diagnostics — and SHALL NOT be called by the orchestrator on the canonical playback path. The orchestrator MAY continue to call `/resolve` from contract tests that need to assert URL shape, but SHALL NOT depend on `/resolve` for end-user playback. No stability guarantees are made for the response envelope of `/resolve`.

#### Scenario: /resolve still returns a URL when called directly

- **WHEN** an operator runs `curl -X POST http://127.0.0.1:3000/resolve -d '{"kind":"live_radio","name":"radio4"}'` from the guest's root netns
- **THEN** the response is HTTP 200 with a body containing `tier`, `title`, and `stream_url`
- **AND** the URL is byte-identical to what slice 6 produced for the same input (debug parity)

#### Scenario: Orchestrator does not call /resolve on the playback path

- **WHEN** an operator inspects the orchestrator's MCP `play_live_radio` / `play_audio` handlers, the voice BBC play skill, and `crates/radiobox-orchestrator/src/resolve/{play,candidates}.rs`
- **THEN** none of them issue a request to `POST /resolve`; they call `/play`, `/resolve/candidates`, `/resolve/chosen` and `/play/chosen` only
- **AND** the orchestrator has no production caller of `/resolve`

#### Scenario: /resolve does not appear in the orchestrator's MCP envelope

- **WHEN** any MCP tool returns its envelope to a caller
- **THEN** the envelope does not contain a `stream_url` field at any nesting level
- **AND** the envelope does not reference `/resolve` in any string field

### Requirement: `/resolve` slice-7 demotion is now in effect

The resolver's `/resolve` endpoint, which slice 6 documented as transitional, SHALL be demoted by slice 7 to a debug-only side door. The canonical playback contract SHALL be `POST /play { content_ref }`. The slice-6 statement that "this slice's `/resolve` returning a stream URL is a transitional contract" is now fulfilled.

#### Scenario: Spec text reflects the slice-7 fulfilment

- **WHEN** a developer reads `openspec/specs/content-resolution-service/spec.md` after slice 7 archives
- **THEN** the spec describes `/play`/`/pause`/`/stop`/`/state` as the canonical surface
- **AND** the spec describes `/resolve` as a debug-only side door retained for diagnostics
- **AND** there is no remaining reference to `/resolve` as the orchestrator's happy-path endpoint

### Requirement: Resolver detects mpv start failures

The resolver SHALL enforce a *spawn-to-playing* timeout of 15 seconds on the running mpv child: mpv must report `idle-active=false` within this window after spawn. On timeout, the resolver SHALL kill mpv and transition state to `error` with typed error kind `playback_failed_to_start`.

Mid-stream stall detection and recovery is specified by the `playback` capability's "Resolver detects mid-stream playback stalls and recovers automatically" requirement; this requirement does not carry a stalled-stream clause.

#### Scenario: mpv that never starts playing is killed

- **WHEN** an mpv child is spawned for a stream URL that mpv cannot fetch (e.g. 403 with no session)
- **AND** 15 seconds elapse without mpv reporting `idle-active=false`
- **THEN** the resolver kills mpv
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_failed_to_start", "message": "..." }`

#### Scenario: Unexpected mpv exit transitions state to error

- **WHEN** mpv exits non-zero (or with a non-zero signal) while the resolver expects it to be playing
- **THEN** the resolver's SIGCHLD handler captures the exit code
- **AND** `GET /state` reports `{ "state": "error", "reason": "playback_exited", "message": "mpv exited with code <n>" }`

### Requirement: Resolver exposes candidate listing and chosen-candidate resolution as the canonical resolution surface

The resolver SHALL expose two orchestrator-facing resolution endpoints, which together with the playback API (`POST /play`, `POST /play/chosen`, see "Resolver exposes a playback API as the canonical orchestrator-facing surface") and the programme episode listing (`GET /programmes/:programme_id/episodes`, specified in the `episode-navigation` capability) form the whole canonical content-resolution contract:

- `POST /resolve/candidates` accepting `{ "name": string }` and returning `{ "query": string, "candidates": [ { "programme_id": string, "title": string, "href": string, "source": "tier1" | "tier3", "score": number, "phonetic": boolean } ] }`. The resolver SHALL NOT pick a winner on this endpoint; ranking and the play/ask/refuse verdict are the orchestrator's (see the `content-resolution` capability, "On-demand candidate extraction and ranking" and "On-demand resolution produces one verdict…").
- `POST /resolve/chosen` accepting one candidate object exactly as returned by `/resolve/candidates`, plus an optional `episode_pid`, and returning the `Resolved` body (`tier`, `title`, `stream_url`, `programme_id`, `vpid`, `expires_at`, `episode_pid`) for that candidate, with the same typed error envelope and HTTP status mapping as the rest of this capability.

Both chosen-candidate bodies (`/resolve/chosen` and `/play/chosen`) SHALL share one schema and one handler body, SHALL accept every field the candidate list emits plus the optional `episode_pid` (pattern `^[a-z0-9]{6,12}$`; a malformed value is HTTP 400), and SHALL silently strip fields the schema does not list (`additionalProperties: false` under the resolver's validator removes unknown properties rather than rejecting the body). The orchestrator echoes the whole candidate back, so a resolver older than the orchestrator drops the fields it does not know and behaves as before — a mixed deploy degrades to today's behaviour rather than failing. The resolver SHOULD still deploy first so new fields take effect immediately.

Live-radio requests and Tier-1 short-circuit hits do not use this two-step surface: they go straight through `POST /play { kind, name }`. `POST /resolve` is NOT part of the canonical surface (see "Resolver `/resolve` is a debug-only side door").

#### Scenario: Candidate listing returns ranked-input candidates without choosing

- **WHEN** the orchestrator sends `POST /resolve/candidates` with body `{ "name": "more or less" }`
- **THEN** the response is HTTP 200 with `query: "more or less"` and a `candidates` array
- **AND** each candidate carries `programme_id`, `title`, `href`, `source`, `score` and `phonetic`
- **AND** the response contains no `stream_url` and no field naming a single winner

#### Scenario: Chosen candidate resolves to a stream URL

- **WHEN** the orchestrator sends `POST /resolve/chosen` with one candidate object copied verbatim from a prior `/resolve/candidates` response
- **THEN** the response is HTTP 200 with `tier`, `title`, `stream_url`, `programme_id`, `vpid`, `expires_at`
- **AND** for a `source: "tier1"` candidate the `stream_url` is the latest RSS enclosure URL; for a `source: "tier3"` candidate it is the MediaSelector HLS URL obtained via the in-process BBC ID session

#### Scenario: Chosen candidate with an episode pid resolves that episode

- **WHEN** the orchestrator sends `POST /resolve/chosen` with a `source: "tier1"` candidate and `episode_pid` of an older feed item
- **THEN** the `stream_url` is that item's enclosure URL, not the newest item's

#### Scenario: Chosen-candidate bodies reject unknown fields

- **WHEN** the orchestrator sends `POST /resolve/chosen` or `POST /play/chosen` with a candidate carrying a field the resolver's schema does not list (for example an `episode_pid` sent to a resolver that predates this capability)
- **THEN** (despite the historical scenario title) the unknown field is removed before the handler runs and the request proceeds as if it were absent (HTTP 200; the newest episode plays)
- **AND** a listed field with a malformed value (an `episode_pid` failing its pattern) is HTTP 400

#### Scenario: Unknown-entity on the candidate path does not fall back

- **WHEN** the orchestrator sends `POST /resolve/candidates` with a name that matches nothing in the Tier 1 catalog, the programmes index, or the Tier 3 search
- **THEN** the response is HTTP 200 with an empty `candidates` array (the no-candidates verdict is the orchestrator's)
- **AND** no tier fallback beyond the ordering already specified in "Tier ordering and fallback are owned by the resolver" is attempted

### Requirement: Orchestrator-facing response shapes are pinned by resolver-generated contract fixtures

For every orchestrator-facing route — `GET /programmes/:programme_id/episodes` (plain, with `edition_of`, with `limit`), `POST /play` (live radio, tier 1), `POST /play/chosen` (tier 1 by pid, tier 3), `GET /state` (idle, playing on-demand, playing live, paused), `POST /resolve/candidates`, `POST /resolve/chosen`, and the typed error envelopes (`unknown_entity`, `upstream_bad`, `validation`) — the resolver's own test suite SHALL run the real route handler against fixed inputs and write the response body it emits to a version-controlled contract file, one file per case, shared with the orchestrator. A change to a route's emitted shape SHALL fail the resolver's tests until the contract file is deliberately regenerated. The orchestrator's tests SHALL build their resolver stubs for those routes from the same contract files, and SHALL fail when a contract file carries a field the orchestrator's typed model does not know, or lacks one the orchestrator requires. The contract files are the single record of the wire shape; the two services' hand-written expectations SHALL NOT diverge from them.

#### Scenario: A resolver shape change fails the resolver's tests first

- **WHEN** a developer changes the `POST /play/chosen` handler so the body no longer carries `episode_pid`
- **THEN** the resolver's contract test fails on the mismatch against the `play-chosen/tier1-by-pid` contract file
- **AND** the failure is visible before any orchestrator test or deploy runs

#### Scenario: The orchestrator's stubs replay the resolver's own bodies

- **WHEN** an orchestrator test stubs `POST /play/chosen` for a tier 1 episode
- **THEN** the stub body is loaded from the `play-chosen/tier1-by-pid` contract file, not typed inline
- **AND** the orchestrator's memory of the playing episode is populated from exactly the fields the resolver emits

#### Scenario: A field one side does not know is a test failure

- **WHEN** a contract file gains a field the orchestrator's model of that route does not declare (or loses one it requires)
- **THEN** the orchestrator's contract-conformance test fails naming the route, the case and the field

### Requirement: Resolver exposes a catalog-match probe

The resolver SHALL expose `GET /catalog/match?q=<text>` returning `{ "pid": string, "title": string, "score": number } | null`. The match SHALL be computed against the in-memory podcast-directory catalog using the same canonical symmetric scorer the merged search path uses (`scoreTitle`), with the most recently published entry winning an exact score tie. The endpoint SHALL return the score on every hit — the caller owns the threshold, so a decision band can change without a resolver change.

The endpoint SHALL be read-only, SHALL NOT start a browser, and SHALL NOT perform network I/O: it answers from the already-loaded catalog so it can sit on the latency-critical routing path. A request whose `q` is missing, blank, or not a single string value SHALL be rejected with HTTP 400 and the resolver's standard `{ "error": { "kind", "message" } }` envelope, before any catalog scan.

#### Scenario: A catalog title returns a scored match

- **WHEN** the orchestrator requests `GET /catalog/match?q=more or less`
- **AND** the catalog contains a "More or Less" entry
- **THEN** the response is HTTP 200 with that entry's `pid` and `title`
- **AND** `score` is a number in `[0, 1]`

#### Scenario: A non-programme query returns null

- **WHEN** the orchestrator requests `GET /catalog/match?q=billie eilish`
- **AND** no catalog title scores above zero against it
- **THEN** the response is HTTP 200 with a `null` body

#### Scenario: Duplicate titles resolve to the freshest edition

- **WHEN** the catalog holds two entries with the same title and different
  `last_publish_date` values
- **AND** a query scores both identically
- **THEN** the returned `pid` is the entry with the more recent `last_publish_date`

#### Scenario: A missing or blank query is rejected without scanning

- **WHEN** the request omits `q` or supplies only whitespace
- **THEN** the response is HTTP 400 carrying `{ "error": { "kind", "message" } }`
- **AND** no catalog scan is performed

#### Scenario: A repeated query parameter is rejected, not crashed on

- **WHEN** the request supplies `q` more than once (`?q=a&q=b`), so the parsed value is an array
- **THEN** the response is HTTP 400 with the same error envelope
- **AND** the handler does not raise a 500

#### Scenario: The probe never blocks on I/O

- **WHEN** the endpoint is called
- **THEN** it answers from the in-memory catalog only
- **AND** it issues no outbound HTTP request and starts no browser page
