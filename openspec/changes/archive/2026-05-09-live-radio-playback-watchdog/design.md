## Update 2026-05-09 — actual root cause

The original capture (CLOSE-WAIT sockets to Akamai, 247 KB unread in `Recv-Q`, mpv stack in `sock_alloc_send_pskb`) was a *symptom*, not the cause. During the post-implementation soak we discovered:

- The resolver spawns mpv with `stdio: ['ignore', 'pipe', 'pipe']` but **never reads** mpv's stdout/stderr.
- mpv writes a TTY-style cache-status line to stderr roughly every ~80 ms (`A: 00:00:01 / 00:00:19 (10%) Cache: 17s/1MB`) — about 1.2 KB/s.
- The Linux default pipe buffer is 64 KB. After ~50 s the buffer fills, and mpv's next `write(2)` to stderr blocks. mpv being single-threaded for I/O, the demuxer freezes with it. `playback-time` stops advancing → looks identical to a network stall → the watchdog kicks in.

Pi soak (2026-05-09) confirms: with the stderr drain (`attachMpvOutputCapture`) plus `--no-terminal` (which silences the cache-status spam at source), 12+ minutes of clean playback with **zero** watchdog respawns, on the same hardware that previously respawned every 2–4 minutes.

**Implications for the rest of this design:**
- The stall-watchdog and respawn machinery still earn their keep as a backstop for genuine network issues (gluetun reconnect, real CDN trouble), but they aren't the primary defence any more.
- The ffmpeg reconnect flag set (`reconnect=1`, `reconnect_streamed=1`, `rw_timeout=4000000`, etc.) is kept as defence-in-depth but is no longer load-bearing for the live-radio dropout pattern observed in this change.
- The decisions below — "stall threshold 6 s", "respawn rate-limit 1/30 s", "kill-and-respawn instead of `loadfile`", "first-playing requires playback-time advance", "ffmpeg reconnect flags" — remain correct as written, but their *motivation* shifts from "the only fix" to "robustness layer".

## Context

Phase 3 deployment runs the resolver and orchestrator as Podman/Quadlet containers on both the Pi (`radiobox-pi`) and the UTM dev VM. The resolver process spawns `mpv` directly (`resolver/src/playback.ts:571`) and controls it over a UNIX socket at `/tmp/mpv-ipc.sock`. mpv runs with `--idle=once`, which keeps the process alive after playback ends (or stalls) so the resolver can issue `loadfile` commands without paying the spawn cost on every transition.

That same `--idle=once` is what hides the failure mode this change targets:

- **Observed**: live Radio 4 playback stops audibly after 2–5 minutes. mpv stays alive and continues to hold `/dev/snd/pcmC2D0p` (the C50 PCM device).
- **Captured 2026-05-09 from the bbc-netns**: `ss -tnpoi` showed four mpv-owned HTTPS sockets in `CLOSE-WAIT` to Akamai (`2.22.44.117:443` and `88.221.87.128:443`); fd=14 had **253 163 bytes unread** in `Recv-Q`. mpv's kernel stack: `sock_alloc_send_pskb` (sleeping in a socket-buffer alloc on the next outbound send).
- **Out of frame**: gluetun's openvpn socket showed `lastrcv: 4.8s` and 41 MB received — VPN tunnel is healthy, CDN is reachable, `X-Ip_is_uk_combined` remains `yes`.

The existing stall detection in `handlePlaybackTimeChange` (`resolver/src/playback.ts:307`) is event-driven: it only checks for stall *when a `playback-time` property-change event arrives*. When mpv stalls, those events stop, so the check never runs. Even if it did fire, it transitions to `error` state without restarting playback. The existing `resolver.mpv.first_playing` check is similarly weak — it returns OK in 0 ms / 0 polls when mpv is in `core-idle: false`, which can be true even before any segment has played.

Net effect today: silent multi-minute death with no in-protocol recovery. The user's only escape is a wake-word retry, which fires `/pause` + `/play` and creates a fresh mpv via `startPlayback()`.

## Goals / Non-Goals

**Goals:**
- Live-radio playback never silently dies. A stall produces an audible-gap recovery (kill + respawn) within seconds, not minutes.
- The fix lives entirely in the resolver. No changes to the orchestrator–resolver HTTP contract, no changes to the satellite, no Quadlet/provisioning churn beyond a resolver image rev.
- Respawn behaviour is observable: every recovery emits a `radiobox.span/v1` span so silent regressions become visible in latency-observability dashboards.
- Reduce the rate at which the watchdog needs to fire by also fixing mpv's reconnect behaviour at the demuxer level — most Akamai keep-alive closures should be invisible to the user.

**Non-Goals:**
- Changing the orchestrator's playback delegation model (`playback` capability requirements) or the resolver's HTTP API surface.
- Re-architecting how mpv is invoked (still one resident process, still IPC-controlled).
- Solving on-demand playback URL expiry. The watchdog applies, but on-demand URLs are signed with a few-minute lifetime; if a stall coincides with URL expiry, respawning on the same URL will fail and the watchdog will surface an error rather than retry forever.
- Solving the unrelated canned-ack `PaErrorCode -9997` failure observed on the satellite (filed separately).

## Decisions

### Decision: Active polling timer, not event-driven stall detection

**What:** Replace the in-handler stall check in `handlePlaybackTimeChange` with a `setInterval` that runs while `currentState.state === 'playing'`. Each tick reads the cached `currentState.mediaTime` (already maintained by the existing property-change subscription) and compares it against the last advancing value plus a wall-clock timestamp.

**Why:** The bug we are fixing is precisely "events stop arriving." Any check that lives inside a `playback-time` event handler is unreachable in the failure mode. The poll interval is cheap (a single property comparison, no IPC round-trip) and the existing `observe_property` subscription keeps `currentState.mediaTime` fresh whenever mpv is healthy.

**Alternatives considered:**
- *Active IPC `get_property playback-time` polling at 1 Hz.* Rejected — adds avoidable IPC traffic and depends on mpv's command-loop being responsive, which is exactly the thing under suspicion.
- *Kernel-level `ss`/`/proc` watching for CLOSE-WAIT accumulation.* Rejected — pierces too many abstraction layers, and the netns is shared with gluetun/chromium so distinguishing mpv's sockets requires PID filtering. The `playback-time` proxy captures the same signal at a much higher level.

### Decision: Stall threshold 6 s, respawn rate-limit 1 / 30 s

**What:**
- A stall is declared when `playback-time` has not advanced by ≥ 0.5 s for ≥ 6 s of wall clock (configurable via `RADIOBOX_PLAYBACK_STALL_MS`, default `6000`).
- Respawns are rate-limited to one per 30 s per `currentContentRef`. If two consecutive stalls occur within 30 s on the same URL, the second transitions to the existing `error` state with `reason: 'playback_stalled_repeatedly'` instead of respawning.

**Why:** BBC HLS segments are typically 6 s. A stall threshold below the segment length will false-positive on legitimate buffering. A threshold materially above 6 s leaves the user in silence longer than necessary. 6 s is the smallest threshold that beats the segment cadence; the existing 30 s threshold (in current code) is set up to detect "obvious" stalls but is far longer than needed for live recovery and is also event-gated so it doesn't actually fire.

The 1-respawn-per-30-s ceiling stops a thrash loop if the underlying URL is broken (CDN 403, VPN egress regression, IP rotation). It surfaces the failure to `/state` rather than masking it with constant restarts.

**Alternatives considered:**
- *Exponential backoff (1 s, 2 s, 4 s …).* Rejected for v1 — added complexity for marginal benefit; the failure mode we've measured is "stalls every few minutes," not "stalls every second." Can be added later if the simple ceiling proves insufficient.

### Decision: Recovery is kill-and-respawn, not `loadfile`

**What:** On stall, call the existing `killMpv('SIGTERM')` then re-enter `startPlayback(currentContentRef)`. This reuses the existing socket cleanup, ALSA settle delay (`RESPAWN_SETTLE_MS`), and IPC reconnection logic.

**Why:** The captured failure mode included CLOSE-WAIT socket accumulation and a kernel-level send block. Sending `loadfile` to a hung mpv (which is what `playback-control/resume` would do) keeps those sockets in the same process; we have no evidence mpv recovers them on its own. Killing mpv cleans the kernel state along with the user-space state. The existing kill path already handles SIGTERM → 2 s grace → SIGKILL (`KILL_GRACE_MS`).

**Alternatives considered:**
- *Send `stop` then `loadfile` over IPC.* Rejected — relies on mpv's command loop being responsive while the process is parked in `sock_alloc_send_pskb`. Likely to time out at `IPC_COMMAND_TIMEOUT_MS = 1000` and force the kill path anyway.

### Decision: First-playing readiness requires `playback-time` to advance

**What:** Replace `resolver.mpv.first_playing` (currently polls `core-idle === false`) with a check that requires two consecutive `playback-time` samples ≥ 0.5 s apart, polled at 100 ms with a 5 s timeout. The new check uses the same span shape (`stage: resolver.mpv.first_playing`, `attrs.poll_count`, `attrs.timeout_ms`) so existing dashboards keep working.

**Why:** The current check returned `dur_ms: 0, poll_count: 0` in the captured failure window — it was satisfied immediately because mpv had already gone `core-idle: false`, but no audio was ever produced. A `playback-time`-advance check would have caught it.

### Decision: Switch mpv HLS demuxer to ffmpeg with reconnect flags

**What:** Append `--demuxer-lavf-o=reconnect=1,reconnect_streamed=1,reconnect_delay_max=5,reconnect_on_network_error=1,reconnect_on_http_error=4xx,5xx` to `buildMpvArgs` for live-radio playback. Keep mpv's native HLS demuxer for non-HLS content (Tier 1 RSS-served podcast MP3s, etc.) by gating on `contentRef.url.endsWith('.m3u8')` or `contentRef.tier === 'tier2'`.

**Why:** The first-line defence against Akamai keep-alive closures is mpv reconnecting transparently before the watchdog has anything to detect. ffmpeg's `reconnect_on_network_error` plus `reconnect_on_http_error=4xx,5xx` covers exactly the failure mode we measured (server-side FIN with bytes pending).

**Risk:** ffmpeg's HLS demuxer has historically had different segment-discontinuity handling than mpv's native one. If we observe seeking/glitch regressions on Tier 3 browser-handed-off playback, we narrow the gate to "live-radio Tier 2 only."

**Alternatives considered:**
- *Disable HTTP keep-alive.* Rejected — would force a TCP+TLS handshake every segment (~6 s), wasting throughput for no robustness gain when reconnect is available.

### Decision: Recovery span schema

**What:** On every successful watchdog respawn emit a span:

```
stage: resolver.mpv.respawn
attrs: {
  reason: "stall",                    // or "first_playing_failed"
  stall_ms: <wall-clock since last advance>,
  last_playback_time: <seconds>,
  consecutive: <count of recent respawns on this URL>,
  url_tier: "tier2",
  station: "<bbc id if live-radio>"
}
```

**Why:** Slots into the existing `radiobox.span/v1` pipeline (see `latency-observability` capability). A counter on `consecutive` alarms in the dashboard catches "the watchdog is firing every minute" before the user notices.

## Risks / Trade-offs

- **Risk:** The watchdog respawns mpv during a legitimate buffer underrun on a flaky network, causing more user-visible glitches than the underlying network would have produced on its own.
  → *Mitigation:* 6 s threshold beats the segment length, so transient buffer dips within a segment don't trigger. The 1/30 s ceiling caps thrash. ffmpeg's `reconnect=1` handles the common case before the watchdog is needed.

- **Risk:** Active poll runs while mpv's IPC connection is already broken (e.g. socket file deleted underfoot), so `currentState.mediaTime` is frozen at a stale value and we needlessly respawn a healthy mpv.
  → *Mitigation:* The poll only runs while `currentState.state === 'playing'`. The existing `'close'` handler on `ipcSocket` clears `ipcConnected`. Add a guard: if `ipcConnected === false`, skip the stall check (the next `loadfile` flow will reconcile state).

- **Risk:** Switching to ffmpeg's HLS demuxer regresses Tier 3 (browser-handed-off) playback or on-demand podcasts.
  → *Mitigation:* Gate the flag on URL/tier so the change is scoped to live-radio HLS. Keep an integration test that plays a known-good Tier 1 podcast end-to-end against the new flags.

- **Trade-off:** Audible gap during recovery. Empirically the kill+respawn path is ~300 ms (`RESPAWN_SETTLE_MS`) plus mpv spawn-to-first-segment (~1–3 s on the Pi). The user-stated tolerance ("pause and recover would be ok") accepts this.

- **Trade-off:** A defective resolver image rolling out to both the Pi and UTM at once via `make deploy-pi` / `make deploy-utm` is the only deployment risk. Watchdog logic is opt-out via `RADIOBOX_PLAYBACK_STALL_MS=0` if it misbehaves in the field.
