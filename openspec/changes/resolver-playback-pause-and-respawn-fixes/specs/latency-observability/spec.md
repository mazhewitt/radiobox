## MODIFIED Requirements

### Requirement: Resolver stages

The resolver component SHALL emit spans for the following stages while handling a `/play`, `/stop`, or `/resolve` request:

- `resolver.tier1` — RSS attempt.
- `resolver.tier2` — BBC API attempt.
- `resolver.tier3` — Playwright browser attempt.
- `resolver.mpv.first_playing` — interval from mpv launch to first observed `playback-time` advance (≥ 0.5 s within a 5 s outer timeout). On timeout the span emits `ok: false` with `attrs.reason: "no_playback_time_advance"`.
- `resolver.mpv.respawn` — emitted whenever the playback watchdog kills and respawns mpv on a stalled live-radio HLS stream, or surfaces a repeat-stall failure as `error` once the retry ceiling is reached. Carries `attrs.reason` (`"stall"`; `"exited"`, `"ended"`, `"failed_to_start"` or `"respawn_failed"` for a backoff respawn after the previous attempt's mpv exited, reached end of stream, failed to start, or failed to respawn; or `"playback_stalled_repeatedly"`), `attrs.stall_ms`, `attrs.last_playback_time`, `attrs.consecutive`, `attrs.url_tier`, and (for live-radio) `attrs.station`; the `"playback_stalled_repeatedly"` span additionally carries `attrs.attempts`, the number of respawns made in the stall episode.

For each tier span, `attrs.outcome` SHALL be one of `"win"` (this tier produced the result), `"miss"` (tried but did not produce a result), or `"skip"` (not attempted, e.g., because a higher-priority tier already won).

A `resolver.tier1` span with `attrs.outcome = "miss"` SHALL additionally carry `attrs.miss_reason`, a bounded string naming the cause: one of `"fetch_failed"` (no response arrived on either attempt), `"not_found"` (HTTP 404 — the feed does not exist), `"http_error"` (any other non-2xx, after the 5xx retry), `"body_read_failed"` (headers arrived but the body did not), `"parse_failed"` (the body is not parseable XML), `"empty_feed"` (parsed, zero `<item>` elements), `"no_enclosure"` (the newest item carries no playable URL), or `"unknown"` (the failure was not a typed resolver error).

There is deliberately no `"timeout"` value. The Tier 1 fetch sets no deadline of its own, so a timeout reaches the resolver as an ordinary transport error and cannot be distinguished from a refused connection at that layer; what separates them is the span's `dur_ms` together with which side of the response headers failed — `"fetch_failed"` (nothing arrived) versus `"body_read_failed"` (headers did). A `"timeout"` value SHALL only be introduced alongside an explicit deadline that produces it.

#### Scenario: Tier 1 miss names its cause

- **WHEN** a Tier 1 RSS resolution fails for any reason
- **THEN** the `resolver.tier1` span records `attrs.outcome = "miss"` with `attrs.miss_reason` set to the bounded value identifying the cause
- **AND** a transient failure that succeeds on the bounded retry produces `attrs.outcome = "win"` and no `miss_reason`, so the attribute counts genuine turn failures rather than blips

#### Scenario: Tier spans emitted with outcome

- **WHEN** the resolver handles a content-resolution request
- **THEN** spans `resolver.tier1`, `resolver.tier2`, `resolver.tier3` are emitted as appropriate
- **AND** each span's `attrs.outcome` is `"win"`, `"miss"`, or `"skip"`
- **AND** exactly one tier span per request has `attrs.outcome = "win"` on a successful resolution

#### Scenario: VPN-required tier is skipped without VPN

- **WHEN** VPN is not active and the resolver attempts a content-resolution request
- **THEN** `resolver.tier2` and `resolver.tier3` spans (if emitted) record `attrs.outcome = "skip"` with `attrs.skip_reason = "vpn_inactive"`
- **AND** `resolver.tier1` may still be attempted normally

#### Scenario: First-playing span captures playback start latency

- **WHEN** mpv is launched for a successful resolution
- **THEN** a `resolver.mpv.first_playing` span is emitted
- **AND** `dur_ms` reflects the interval from mpv spawn to observed `playing` state
- **AND** `ok` is false if the playback-start poll loop times out

#### Scenario: Respawn span captures watchdog recovery

- **WHEN** the resolver's playback watchdog kills mpv and respawns it on the same `ContentRef.url` after a mid-stream stall
- **THEN** a `resolver.mpv.respawn` span is emitted with `attrs.reason: "stall"` and `attrs.stall_ms` reflecting the wall-clock time since the last advancing `playback-time`
- **AND** `attrs.consecutive` reflects this respawn's position in the current stall episode (1 for the first respawn, incremented on each further respawn while the stall persists; reset when playback advances, the user pauses, stops, seeks (`/seek`) or issues a fresh `/play`; a stream swap the resolver makes on its own does not reset it)

#### Scenario: Repeat-stall span surfaces as error rather than respawn

- **WHEN** the watchdog detects a stall and 10 minutes have passed since the first stall of the current stall episode
- **THEN** the resolver does NOT spawn another mpv process
- **AND** emits a `resolver.mpv.respawn` span with `attrs.reason: "playback_stalled_repeatedly"`, `attrs.consecutive >= 2` and `attrs.attempts` set to the number of respawns made in the episode
- **AND** transitions `/state` into `error` so the orchestrator can surface the failure

#### Scenario: Backoff respawns each emit a span

- **WHEN** a stream stays stalled after a watchdog respawn
- **THEN** each further respawn, spaced by the 5 s / 10 s / 20 s / 30 s / every-30 s backoff, emits its own `resolver.mpv.respawn` span with `attrs.reason: "stall"` and `attrs.consecutive` one higher than the previous span
- **AND** a stall of the "playing but no `playback-time` for 10 s" kind emits the same span, with `attrs.stall_ms` measured from entering `playing`
- **AND** a respawn booked because the previous attempt's mpv exited, reached end of stream, failed to start, or failed to respawn emits the span with `attrs.reason` `"exited"`, `"ended"`, `"failed_to_start"` or `"respawn_failed"` respectively, `attrs.stall_ms` measured from the first stall of the episode, and `attrs.consecutive` one higher than the previous span
