## ADDED Requirements

### Requirement: Resolver drains mpv's stdout and stderr pipes

The resolver SHALL spawn mpv with stdout and stderr piped, and SHALL attach a reader to each pipe so that lines are continuously consumed and surfaced as structured log entries (one entry per line). The resolver SHALL ALSO pass `--no-terminal` to mpv so that mpv suppresses its TTY-style cache-status updates at source.

**Why:** Without a reader, the OS pipe buffer (default 64 KB on Linux) fills within ~50 s of normal mpv operation, mpv's next `write(2)` to the pipe blocks, and the single-threaded I/O loop freezes the HLS demuxer. From the watchdog's perspective this is indistinguishable from a network stall, and was the actual root cause of the 2-to-4-minute dropout cadence observed before this requirement was implemented (Pi soak 2026-05-09).

#### Scenario: mpv stderr is continuously drained while playback is active

- **WHEN** the resolver has spawned mpv for any tier of content
- **THEN** the resolver SHALL attach `data` listeners to mpv's `stdout` and `stderr` streams
- **AND** SHALL emit each newline-terminated line as a structured JSON log entry (with at minimum `msg`, `mpv_pid`, and `mpv_line` fields)
- **AND** the OS pipe buffer for mpv's stderr SHALL NOT fill during normal playback

#### Scenario: mpv runs with --no-terminal to suppress cache-status spam

- **WHEN** the resolver builds the mpv argv (any tier)
- **THEN** the argv SHALL include `--no-terminal`
- **AND** the cache-status `A: HH:MM:SS / HH:MM:SS (NN%) Cache: …` lines SHALL NOT appear in mpv's stderr output

### Requirement: Resolver detects mid-stream playback stalls and recovers automatically

The resolver SHALL run a stall watchdog while playback state is `playing` that samples the cached `playback-time` value at no slower than 2 Hz wall-clock cadence. When `playback-time` has not advanced by at least 0.5 seconds for `RADIOBOX_PLAYBACK_STALL_MS` (default `6000` ms), and the playback state is `playing` (not `paused`), the resolver SHALL kill the running mpv process and respawn it on the same `ContentRef` URL. The respawn SHALL emit a `radiobox.span/v1` span with `stage: "resolver.mpv.respawn"` carrying at minimum `attrs.reason`, `attrs.stall_ms`, `attrs.last_playback_time`, and `attrs.consecutive`.

The watchdog SHALL be rate-limited to one respawn per 30 seconds per `ContentRef.url`. A stall occurring within 30 seconds of a previous watchdog-triggered respawn on the same URL SHALL transition to the `error` state with `error.message` containing `"playback_stalled_repeatedly"` instead of respawning, so that a broken upstream URL is surfaced in `/state` rather than masked by an infinite restart loop.

The watchdog SHALL skip the stall check when the IPC connection to mpv is not currently `connected`, because a frozen `currentState.mediaTime` in that case reflects lost telemetry rather than playback failure.

#### Scenario: Stalled live stream is recovered within stall threshold + spawn time

- **WHEN** live-radio playback is in state `playing` with `mediaTime` advancing normally
- **AND** mpv stops advancing `playback-time` for `RADIOBOX_PLAYBACK_STALL_MS` of wall-clock time while `pause` is `false`
- **THEN** the resolver kills the mpv process and respawns it on the same `ContentRef.url`
- **AND** emits a `radiobox.span/v1` span with `stage: "resolver.mpv.respawn"` and `attrs.reason: "stall"`
- **AND** `/state` reports `playing` again once the new mpv reaches first-segment playback

#### Scenario: Repeated stalls within 30 seconds surface as error instead of looping

- **WHEN** a watchdog respawn has occurred within the last 30 seconds for the current `ContentRef.url`
- **AND** `playback-time` again fails to advance for `RADIOBOX_PLAYBACK_STALL_MS`
- **THEN** the resolver does NOT spawn a third mpv process
- **AND** transitions playback state to `error` with `error.message` containing `"playback_stalled_repeatedly"`
- **AND** `/state` returns the error envelope so the orchestrator can surface the failure

#### Scenario: Watchdog does not fire while paused

- **WHEN** the orchestrator has issued `/pause` and playback state is `paused`
- **AND** `playback-time` does not advance (the expected behaviour while paused)
- **THEN** the watchdog does NOT count the time-without-advance as a stall
- **AND** does NOT respawn mpv

#### Scenario: Watchdog skips check when IPC is disconnected

- **WHEN** the mpv IPC socket reports `'close'` without playback state having transitioned to `stopped` or `idle`
- **AND** `currentState.mediaTime` is therefore frozen at a stale value
- **THEN** the watchdog SHALL NOT interpret the frozen value as a stall
- **AND** the existing IPC reconnection or unexpected-exit handling SHALL drive the next state transition

#### Scenario: Watchdog can be disabled via env

- **WHEN** the resolver starts with `RADIOBOX_PLAYBACK_STALL_MS=0`
- **THEN** the watchdog stall check is disabled
- **AND** mpv stalls do not trigger automatic respawn (legacy behaviour, used as an opt-out if the watchdog misbehaves in the field)

### Requirement: First-playing readiness requires playback-time to advance

The resolver's `resolver.mpv.first_playing` readiness gate SHALL require two consecutive `playback-time` samples that are at least 0.5 seconds apart, polled at no slower than 10 Hz, with a 10-second outer timeout. The gate SHALL NOT be satisfied solely by `core-idle` flipping to `false` or by the existence of a non-null `playback-time` value, because mpv can report both while still failing to produce audio (the failure mode that motivated the watchdog requirement above). The 10-second budget covers the cold-start HLS manifest + first-segment fetch under the live-radio reconnect flag set; a tighter budget (e.g. 5 s) was empirically observed to false-positive on cold start even when playback subsequently began advancing within ~6 s.

The emitted span SHALL retain the existing shape (`stage: "resolver.mpv.first_playing"`, `attrs.timeout_ms`, `attrs.poll_count`, plus an existing `ok: boolean`) so that downstream dashboards continue to function. A failure of the gate SHALL emit `ok: false` with `attrs.reason: "no_playback_time_advance"` and SHALL be treated by the resolver `/play` handler as a playback error.

#### Scenario: Healthy mpv passes the readiness gate within timeout

- **WHEN** mpv has been spawned successfully on a Tier 2 HLS URL
- **AND** mpv reports two `playback-time` samples 0.5 s apart within 10 seconds
- **THEN** `resolver.mpv.first_playing` emits `ok: true` with `attrs.poll_count` reflecting the actual number of samples observed
- **AND** the `/play` request returns HTTP 200 with `{state: "playing", ...}`

#### Scenario: mpv that goes idle without producing audio fails the gate

- **WHEN** mpv reports `core-idle: false` and a non-null `playback-time`
- **AND** `playback-time` does not advance by at least 0.5 s within 10 seconds
- **THEN** `resolver.mpv.first_playing` emits `ok: false` with `attrs.reason: "no_playback_time_advance"`
- **AND** the resolver `/play` handler treats this as a playback error rather than reporting success

### Requirement: Live-radio HLS playback uses ffmpeg demuxer with reconnect flags

The resolver SHALL pass HLS-specific reconnect options to mpv when the resolved URL is a live-radio HLS manifest, so that transient HTTP keep-alive closures by upstream CDNs (e.g. Akamai) recover transparently before the watchdog stall threshold elapses. The flag set SHALL set the following ffmpeg AVOptions on mpv's lavf demuxer: `reconnect=1`, `reconnect_streamed=1`, `reconnect_delay_max=5`, `reconnect_on_network_error=1`, `reconnect_on_http_error=4xx,5xx`, `rw_timeout=4000000`, `multiple_requests=0`. `multiple_requests=0` is the load-bearing option: it disables HTTP/1.1 persistent connection reuse so every HLS segment fetch opens a fresh TCP+TLS connection, which prevents the CDN's idle-FIN from leaving mpv with a half-closed socket to reuse on the next segment (the failure mode driving the watchdog to fire every ~2-4 min on the pre-fix soak). `rw_timeout=4000000` (4 seconds in microseconds) is a backstop: if a fresh connection itself stalls, the 4-second read timeout (deliberately under the 6-second watchdog threshold) lets ffmpeg's `reconnect_on_network_error=1` path fire in-process before the watchdog has to kill mpv. The flag set SHALL NOT include `reconnect_at_eof=1` — every HLS segment ends in EOF by design, and that option causes ffmpeg to endlessly re-fetch each segment URL and the HLS demuxer to collapse on `parse_playlist error Immediate exit requested`. These SHALL be passed as individual `--demuxer-lavf-o-append=<key>=<value>` flags rather than a single comma-separated `--demuxer-lavf-o=` value, because mpv's option-list parser splits the latter at commas and would reject the comma-bearing `4xx,5xx` value.

The flag set SHALL only be applied to URLs whose resolved tier is `tier2` AND whose path ends in `.m3u8`, so that Tier 1 (RSS-served podcast MP3s) and Tier 3 (browser-handed-off) playback are unaffected unless explicitly extended.

#### Scenario: Live-radio mpv args include ffmpeg reconnect options

- **WHEN** the resolver spawns mpv for a Tier 2 live-radio HLS URL (path ending in `.m3u8`)
- **THEN** the argv passed to mpv SHALL include each of `--demuxer-lavf-o-append=reconnect=1`, `--demuxer-lavf-o-append=reconnect_streamed=1`, `--demuxer-lavf-o-append=reconnect_delay_max=5`, `--demuxer-lavf-o-append=reconnect_on_network_error=1`, `--demuxer-lavf-o-append=reconnect_on_http_error=4xx,5xx`, `--demuxer-lavf-o-append=rw_timeout=4000000`, and `--demuxer-lavf-o-append=multiple_requests=0`
- **AND** the argv SHALL NOT include `--demuxer-lavf-o-append=reconnect_at_eof=1`

#### Scenario: Tier 1 podcast playback does not get the live-radio reconnect flags

- **WHEN** the resolver spawns mpv for a Tier 1 podcast MP3 URL
- **THEN** the argv passed to mpv SHALL NOT include any `--demuxer-lavf-o`-style flag
- **AND** existing podcast playback behaviour is preserved unchanged
