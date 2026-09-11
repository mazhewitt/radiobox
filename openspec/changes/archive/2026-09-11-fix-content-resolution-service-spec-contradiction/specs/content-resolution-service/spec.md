## ADDED Requirements

### Requirement: Resolver exposes candidate listing and chosen-candidate resolution as the canonical resolution surface

The resolver SHALL expose two orchestrator-facing resolution endpoints, which together with the playback API (`POST /play`, `POST /play/chosen`, see "Resolver exposes a playback API as the canonical orchestrator-facing surface") form the whole canonical content-resolution contract:

- `POST /resolve/candidates` accepting `{ "name": string }` and returning `{ "query": string, "candidates": [ { "programme_id": string, "title": string, "href": string, "source": "tier1" | "tier3", "score": number, "phonetic": boolean } ] }`. The resolver SHALL NOT pick a winner on this endpoint; ranking and the play/ask/refuse verdict are the orchestrator's (see the `content-resolution` capability, "On-demand candidate extraction and ranking" and "On-demand resolution produces one verdict…").
- `POST /resolve/chosen` accepting one candidate object exactly as returned by `/resolve/candidates` and returning the `Resolved` body (`tier`, `title`, `stream_url`, `programme_id`, `vpid`, `expires_at`) for that candidate, with the same typed error envelope and HTTP status mapping as the rest of this capability.

Both chosen-candidate bodies (`/resolve/chosen` and `/play/chosen`) SHALL reject unknown fields (`additionalProperties: false`) AND SHALL accept every field the candidate list emits, because the orchestrator echoes the whole candidate back. Adding a field to the candidate list therefore requires the resolver to accept it first (resolver deploys before orchestrator).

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

#### Scenario: Chosen-candidate bodies reject unknown fields

- **WHEN** the orchestrator sends `POST /resolve/chosen` or `POST /play/chosen` with a candidate carrying a field the resolver's schema does not list
- **THEN** the response is HTTP 400 with `error.kind: "validation"`
- **AND** the message names the offending field

#### Scenario: Unknown-entity on the candidate path does not fall back

- **WHEN** the orchestrator sends `POST /resolve/candidates` with a name that matches nothing in the Tier 1 catalog, the programmes index, or the Tier 3 search
- **THEN** the response is HTTP 200 with an empty `candidates` array (the no-candidates verdict is the orchestrator's)
- **AND** no tier fallback beyond the ordering already specified in "Tier ordering and fallback are owned by the resolver" is attempted

## MODIFIED Requirements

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
- **AND** the only remaining production match is the `GET /resolve?q=` search call, which is a tracked defect (`.scratch/bbc-search-endpoint-missing/`), not a sanctioned use of this surface

### Requirement: Resolver `/resolve` is a debug-only side door

The resolver SHALL retain `POST /resolve` accepting the same `content_ref` body and returning a `Resolved` body with `stream_url`. The endpoint SHALL be documented as a debug-only side door — useful for resolver-side tests and ad-hoc diagnostics — and SHALL NOT be called by the orchestrator on the canonical playback path. The orchestrator MAY continue to call `/resolve` from contract tests that need to assert URL shape, but SHALL NOT depend on `/resolve` for end-user playback. No stability guarantees are made for the response envelope of `/resolve`.

#### Scenario: /resolve still returns a URL when called directly

- **WHEN** an operator runs `curl -X POST http://127.0.0.1:3000/resolve -d '{"kind":"live_radio","name":"radio4"}'` from the guest's root netns
- **THEN** the response is HTTP 200 with a body containing `tier`, `title`, and `stream_url`
- **AND** the URL is byte-identical to what slice 6 produced for the same input (debug parity)

#### Scenario: Orchestrator does not call /resolve on the playback path

- **WHEN** an operator inspects the orchestrator's MCP `play_live_radio` / `play_audio` handlers, the voice BBC play skill, and `crates/radiobox-orchestrator/src/resolve/{play,candidates}.rs`
- **THEN** none of them issue a request to `POST /resolve`; they call `/play`, `/resolve/candidates`, `/resolve/chosen` and `/play/chosen` only
- **AND** the single remaining production caller of `/resolve` (`resolve/search.rs`, `GET /resolve?q=`) is on the search path, not the play path, and is tracked as a defect in `.scratch/bbc-search-endpoint-missing/` — this scenario does not sanction it

#### Scenario: /resolve does not appear in the orchestrator's MCP envelope

- **WHEN** any MCP tool returns its envelope to a caller
- **THEN** the envelope does not contain a `stream_url` field at any nesting level
- **AND** the envelope does not reference `/resolve` in any string field

## REMOVED Requirements

### Requirement: Resolver exposes a single content-resolution endpoint

**Reason**: Written by slice 6 when `POST /resolve` was the orchestrator's one call. Slice 7 demoted `/resolve` to a debug-only side door ("Resolver `/resolve` is a debug-only side door", "`/resolve` slice-7 demotion is now in effect") and the ranked on-demand flow made `/resolve/candidates` + `/play/chosen` the real path, but this requirement was never retired, so the spec claimed two different "canonical orchestrator-facing entry points" and one forbade what the other mandated. The title itself ("a single … endpoint") is false.

**Migration**: The canonical resolution surface is now "Resolver exposes candidate listing and chosen-candidate resolution as the canonical resolution surface" (this delta) plus the existing "Resolver exposes a playback API as the canonical orchestrator-facing surface". The retained `POST /resolve` behaviour — `content_ref` in, `Resolved` with `stream_url` out, slice-6 URL parity for live radio / podcast / on-demand / exclusives — is covered by "Resolver `/resolve` is a debug-only side door" and "Resolved response shape is uniform and forward-compatible". No code changes.
