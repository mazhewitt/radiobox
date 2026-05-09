## Why

Live-radio playback silently dies after 2–5 minutes: mpv accumulates `CLOSE-WAIT` HTTPS sockets to BBC's Akamai CDN (one observed with 247 KB unread in `Recv-Q`) and parks in `sock_alloc_send_pskb` while still holding the C50 PCM device. Because mpv is launched with `--idle=once`, the process stays alive and the resolver's only liveness check (`resolver.mpv.first_playing` polling `core-idle` once at startup) reports OK in 0 ms even when the stream has stalled. The user hears the stream cut out and has nothing to recover with except a wake-word retry.

The Phase 3 deployment topology is otherwise healthy (gluetun VPN tunnel active, `X-Ip_is_uk_combined: yes`, CDN reachable from the netns), so this is purely a playback-process robustness gap. A brief audible gap during recovery is acceptable; silent multi-minute death is not.

## What Changes

- Add a resolver-side **playback watchdog** that samples mpv's `playback-time` (or `audio-pts`) at ~1 Hz while the playback state is `playing`. If the timestamp does not advance for a configurable threshold (default ~6 s) — and the stream is not paused — the watchdog kills the mpv process and respawns it on the same resolved URL.
- Replace the existing `resolver.mpv.first_playing` check with one that requires **`playback-time` to actually advance** (not just `core-idle` to be `false`). The current check returns success in 0 ms / 0 polls when mpv is idle, which is the exact failure mode this change exists to detect.
- Switch mpv's HLS demuxer to **ffmpeg with reconnect** (`--demuxer-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5`) so the underlying Akamai keep-alive closures are recovered transparently without the watchdog needing to fire on most segment drops.
- Emit a `radiobox.span/v1` span (`stage: resolver.mpv.respawn`) on every watchdog-triggered respawn carrying the stall duration, last `playback-time`, and consecutive-respawn count, so silent regressions become visible in the existing latency-observability flow.
- Scope is the **live-radio path** (Tier 2 HLS URLs with effectively unbounded lifetime). The on-demand path (Tier 2 signed mediaselector URLs, ~few-minute lifetime) inherits the watchdog but does not get an automatic respawn beyond the URL's signed lifetime; if a stall coincides with URL expiry the watchdog reports rather than retries.

## Capabilities

### New Capabilities
*(none — the behaviour belongs to the existing `playback` capability)*

### Modified Capabilities
- `playback`: adds a watchdog/recovery requirement covering stall detection, automatic respawn for live radio, and the corrected first-playing readiness check. The existing resolver `/play`, `/pause`, `/unpause`, `/stop`, `/state` contracts are unchanged from the orchestrator's perspective.
- `live-radio`: adds a recovery scenario asserting that an mid-stream HLS stall produces an audible-gap recovery, not silent death.

## Impact

- **Code**: `resolver/src/playback.ts` (mpv spawn flags + watchdog loop), `resolver/src/playRoute.ts` (first-playing readiness rewrite), new resolver unit/integration tests.
- **Telemetry**: adds `resolver.mpv.respawn` spans; touches the existing latency-observability schema only by adding a new stage.
- **Deployment target**: Phase 3 / Pi (Podman/Quadlet) and the UTM dev VM; no provisioning changes — this is a resolver image rev only.
- **No API change**: orchestrator–resolver HTTP surface is unchanged; orchestrator continues to delegate playback per the `playback` capability.
- **Risk**: an over-eager watchdog could thrash mpv during legitimate buffer pauses. Mitigated by (a) requiring `playback-time` to be stuck while `paused=false`, (b) a stall threshold longer than typical HLS segment durations (~6 s), and (c) a respawn rate-limit (e.g. max 1 respawn / 30 s) that, if exceeded, surfaces an error in `/state` rather than continuing to thrash.
