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
- **AND** there are no production matches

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
