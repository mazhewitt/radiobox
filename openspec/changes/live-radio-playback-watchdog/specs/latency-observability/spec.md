## MODIFIED Requirements

### Requirement: Resolver stages

The resolver component SHALL emit spans for the following stages while handling a `/play`, `/stop`, or `/resolve` request:

- `resolver.tier1` — RSS attempt.
- `resolver.tier2` — BBC API attempt.
- `resolver.tier3` — Playwright browser attempt.
- `resolver.mpv.first_playing` — interval from mpv launch to first observed `playback-time` advance (≥ 0.5 s within a 5 s outer timeout). On timeout the span emits `ok: false` with `attrs.reason: "no_playback_time_advance"`.
- `resolver.mpv.respawn` — emitted whenever the playback watchdog kills and respawns mpv on a stalled live-radio HLS stream, or surfaces a repeat-stall failure as `error`. Carries `attrs.reason` (`"stall"` or `"playback_stalled_repeatedly"`), `attrs.stall_ms`, `attrs.last_playback_time`, `attrs.consecutive`, `attrs.url_tier`, and (for live-radio) `attrs.station`.

For each tier span, `attrs.outcome` SHALL be one of `"win"` (this tier produced the result), `"miss"` (tried but did not produce a result), or `"skip"` (not attempted, e.g., because a higher-priority tier already won).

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
- **AND** `attrs.consecutive` reflects the number of recent watchdog respawns recorded for the same URL inside the rate-limit window

#### Scenario: Repeat-stall span surfaces as error rather than respawn

- **WHEN** the watchdog detects a stall while a previous respawn already occurred for the same URL inside the 30 s rate-limit window
- **THEN** the resolver does NOT spawn a third mpv process
- **AND** emits a `resolver.mpv.respawn` span with `attrs.reason: "playback_stalled_repeatedly"` and `attrs.consecutive >= 2`
- **AND** transitions `/state` into `error` so the orchestrator can surface the failure
