## MODIFIED Requirements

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
- **THEN** the resolver's MediaSelector call uses the in-process cookies
- **AND** mpv is spawned with `--http-header-fields=Cookie: <jar>` so HLS playlist refreshes and segment fetches authenticate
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
