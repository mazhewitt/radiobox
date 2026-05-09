# playback Specification

## Purpose
Defines the playback architecture where the orchestrator delegates all playback to the resolver via HTTP endpoints. The orchestrator holds no stream URLs, no BBC cookies, and no tier-selection logic on the playback path. CI dry-run mode is controlled by `RADIOBOX_DRY_RUN=true`.

## Requirements

### Requirement: Orchestrator delegates all playback to the resolver

The orchestrator SHALL delegate all playback operations to the resolver via the resolver's `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` endpoints. The orchestrator SHALL hold no stream URLs, no BBC cookie material, and no tier-selection logic on the playback path. The orchestrator SHALL NOT spawn mpv, ssh-shell out to a remote mpv, or fetch stream segments. The orchestrator's MCP `play_*`/`now_playing`/`playback_control` handlers SHALL forward to the corresponding resolver endpoints and map the resolver's response envelope into the existing slice-5 MCP envelope.

#### Scenario: Orchestrator has no playback target enum or mpv invocation

- **WHEN** an operator runs `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|spawn_mpv\|exec.*mpv' crates/radiobox-orchestrator/src/`
- **THEN** there are no matches outside of test or migration-stub files
- **AND** `crates/radiobox-orchestrator/src/playback.rs` and `crates/radiobox-orchestrator/src/playback/` do not exist as production code

#### Scenario: play_live_radio forwards to resolver /play

- **WHEN** an MCP client POSTs `{ "station": "radio4", "heard_text": "..." }` to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator POSTs `{ "kind": "live_radio", "name": "radio4" }` to the resolver's `/play`
- **AND** the orchestrator forwards the resolver's response envelope into the MCP envelope's `result` field
- **AND** the orchestrator's MCP envelope does not contain a stream URL

#### Scenario: playback_control forwards pause/stop to resolver

- **WHEN** an MCP client POSTs `{ "action": "pause" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/pause`
- **AND** the orchestrator forwards the resolver's response into the MCP envelope
- **WHEN** an MCP client POSTs `{ "action": "stop" }` to `/mcp/tools/playback_control`
- **THEN** the orchestrator POSTs to the resolver's `/stop`

#### Scenario: now_playing reads resolver /state

- **WHEN** an MCP client GETs `/mcp/tools/now_playing`
- **THEN** the orchestrator GETs the resolver's `/state`
- **AND** maps the body into the MCP envelope's `result` field
- **AND** the response shape includes `state`, `title`, `position_s`, `duration_s`, `source` — but no `stream_url`

### Requirement: DryRun is a config flag at the resolver-client call site

The orchestrator SHALL recognise `RADIOBOX_DRY_RUN=true` as a CI/test mode that short-circuits the resolver-client call. When set, the orchestrator SHALL NOT make outbound HTTP calls to the resolver for `/play`/`/pause`/`/stop`/`/state` and SHALL return synthetic envelopes representing successful playback. The dry-run mode SHALL replace the slice-5 `RADIOBOX_PLAYBACK_TARGET=dryrun` selector.

#### Scenario: RADIOBOX_DRY_RUN=true short-circuits resolver calls

- **WHEN** the orchestrator starts with `RADIOBOX_DRY_RUN=true`
- **AND** an MCP client POSTs to `/mcp/tools/play_live_radio`
- **THEN** the orchestrator does NOT make an HTTP call to the resolver
- **AND** the response envelope is `{ "ok": true, "tool": "play_live_radio", "result": { "state": "playing", "title": "<dry-run>", ... }, "error": null }`

#### Scenario: RADIOBOX_DRY_RUN unset behaves as the live path

- **WHEN** the orchestrator starts without `RADIOBOX_DRY_RUN` (or with it set to anything other than `true`)
- **THEN** all MCP playback handlers make live HTTP calls to the resolver

### Requirement: Pipeline regression test gates CI

The repository SHALL include an integration test at `crates/radiobox-orchestrator/tests/level4_e2e.rs` that exercises the WAV → intent → resolve → playback pipeline against the `DryRun` target for a curated golden set of WAV files drawn from `sounds/`. This test MUST run in CI and MUST fail the build on a regression.

#### Scenario: Offline CI run against stubbed fixtures

- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e` is invoked without `--features live-pipeline`
- **THEN** the test runs without network, without Ollama, and without the VM, using on-disk snapshots for voice-model and MediaSelector responses
- **AND** asserts the expected `(tool, entity)` pair for each golden WAV
- **AND** asserts a non-empty stream URL for cases that resolve to a stream
- **AND** asserts an error path (no tool call) for the refusal case

#### Scenario: Live developer run against real endpoints

- **WHEN** `cargo test -p radiobox-orchestrator --test level4_e2e --features live-pipeline` is invoked
- **AND** Ollama is running locally and `SOCKS_PROXY` is configured
- **THEN** the test uses the real voice model and the real MediaSelector API
- **AND** performs a live HEAD against each resolved stream URL
- **AND** asserts the same `(tool, entity)` and URL-present invariants as the offline run

#### Scenario: Regression fails loudly

- **WHEN** any golden WAV no longer resolves to its expected `(tool, entity)` pair
- **OR** a resolved URL's HEAD returns an unexpected status under `DryRun`
- **THEN** the test fails with the offending WAV, the actual vs expected tool/entity, and the URL status

### Requirement: Laptop dev VM playback is audible without a host-audio relay

The canonical macOS laptop development path SHALL support audible VM-side playback from the laptop speaker when the orchestrator uses the `vm` playback target. The VM SHALL expose a guest-local audio backend to the playback process running inside the guest, and the path SHALL NOT depend on a TCP-forwarded audio server, a host-local mpv process, or any other host-side playback shim. The same guest-local audio backend SHALL be consumable by the `bbc`-resident playback process or container used for UK-routed playback, so Tier 3 exclusives can be exercised in the laptop dev environment without leaving the target topology.

#### Scenario: VM playback is audible on the laptop speaker

- **WHEN** an operator runs `radiobox play radio4` with `RADIOBOX_PLAYBACK_TARGET=vm` against the canonical Lima-managed laptop guest
- **THEN** the VM-side playback process starts successfully
- **AND** audible output is produced on the laptop speaker via the guest-local audio backend
- **AND** no TCP audio tunnel or separate host-local playback process is required

#### Scenario: BBC-routed playback uses the same guest-local audio backend

- **WHEN** the laptop dev environment plays content that must be consumed from the `bbc` network namespace
- **THEN** the playback process or container inside `bbc` uses the same guest-local audio backend as other VM-side playback
- **AND** audible output is produced on the laptop speaker without bypassing the `bbc` namespace

#### Scenario: Verification fails loudly when the guest audio backend is missing

- **WHEN** provisioning or verification runs against the canonical Lima-managed laptop guest
- **AND** the guest has no usable local audio backend for VM-side playback
- **THEN** the verification step exits non-zero
- **AND** the failure message names the missing guest audio prerequisite
- **AND** the workflow does not silently fall back to a TCP audio relay

### Requirement: Voice stop E2E verifies resolver-owned playback termination

The deployed test suite SHALL include an end-to-end check that starts playback through the voice audio path and stops it through a second voice audio command, proving that playback-control `stop` reaches resolver-owned playback and leaves no active playback process.

#### Scenario: Lima fixture play then stop reaches idle state

- **WHEN** the operator runs the voice stop E2E against the Lima deploy target
- **AND** the test posts `sounds/play-desert-island-discs.wav` to orchestrator `/listen`
- **AND** resolver `/state` reports `playing`
- **AND** the test posts `sounds/stop.wav` to orchestrator `/listen`
- **THEN** the orchestrator response reports `tool` equal to `playback_control`
- **AND** the response result reports action `stop`
- **AND** resolver `/state` eventually reports `idle` or `stopped`
- **AND** the resolver runtime has no active mpv playback process for the previous content

#### Scenario: UTM fixture play then stop uses the same assertions

- **WHEN** the operator runs the same voice stop E2E against the UTM deploy target through `VM_PROVIDER=ssh`
- **THEN** the test performs the same play, state, stop, state, and mpv-process assertions used for Lima
- **AND** any failure output identifies whether playback failed to start, the stop command failed to resolve, resolver `/stop` failed, or mpv remained active

### Requirement: Resolver supports POST /unpause to unpause playback

The resolver SHALL expose a `POST /unpause` endpoint that unpauses the current mpv playback via IPC (`set_property pause false`). The endpoint SHALL return a JSON envelope matching the shape of the existing `/pause` response (`{state, title?, source?, tier?, position_s?, duration_s?}`).

The endpoint name is deliberately `/unpause` (not `/resume`) to avoid colliding with the semantically different `playback_control/resume` MCP action, which re-resolves content via `resolve::play`. `/unpause` is a pure mpv IPC unpause — no resolution, no new playback session.

#### Scenario: Unpause unpauses paused playback

- **WHEN** mpv is paused (playback state is `paused`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends `set_property pause false` via mpv IPC
- **AND** waits up to 200 ms for the property-change event to arrive
- **AND** returns HTTP 200 with `{state: "playing", title: "<current title>", ...}`

#### Scenario: Unpause is a no-op when nothing is playing

- **WHEN** no mpv process is active (playback state is `idle`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "idle"}`
- **AND** does not throw an error
- **AND** does not attempt to send an IPC command

#### Scenario: Unpause is a no-op when already playing

- **WHEN** mpv is already playing (playback state is `playing`)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver returns HTTP 200 with `{state: "playing", title: "<current title>"}`
- **AND** does not throw an error
- **AND** does not send a redundant IPC command

#### Scenario: Live radio unpause after a long pause may skip to live edge

- **WHEN** an HLS live-radio stream has been paused longer than the playlist's segment retention window (typically 6–18 s for BBC streams)
- **AND** the orchestrator POSTs to the resolver's `/unpause`
- **THEN** the resolver sends the unpause IPC command
- **AND** mpv resumes from the closest available segment, which may be the live edge rather than the paused position
- **AND** the resolver returns HTTP 200 with the resulting `{state, title, ...}` envelope rather than treating segment loss as an error

### Requirement: Orchestrator exposes POST /listening/start for external pause orchestration

The orchestrator SHALL expose a `POST /listening/start` endpoint that the satellite calls before opening its capture window. The endpoint SHALL delegate to the resolver's `/pause` and return `{paused: true}` if audio was paused, or `{paused: false}` if no audio was playing (no-op). This endpoint SHALL NOT require a request body and SHALL respond within the orchestrator's standard resolver-call timeout.

#### Scenario: /listening/start pauses active playback

- **WHEN** the resolver is playing audio
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which POSTs to the resolver's `/pause`
- **AND** returns HTTP 200 with `{ok: true, paused: true, state: "paused", ...}` echoing the resolver's envelope

#### Scenario: /listening/start returns paused false when nothing is playing

- **WHEN** the resolver has no active playback (state is `idle`)
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator calls `resolve::pause()` which is a no-op on the resolver
- **AND** returns HTTP 200 with `{ok: true, paused: false, state: "idle"}`

#### Scenario: /listening/start handles resolver unreachable gracefully

- **WHEN** the resolver is unreachable
- **AND** the satellite POSTs to the orchestrator's `/listening/start`
- **THEN** the orchestrator returns HTTP 503 with an error envelope `{ok: false, error: {kind: "resolver_unreachable", ...}}`
- **AND** the satellite is expected to log the failure and proceed with capture (see `audio-duck-on-wake` capability for the satellite-side scenario)

### Requirement: Orchestrator implicitly unpauses after voice pipeline completes

The orchestrator's `POST /listen` handler SHALL call `resolve::unpause()` at the tail of the request, after `execute_voice_resolved_command` (and any TTS `speak` call inside it) has returned, UNLESS the resolved command falls into the no-unpause guard set.

The no-unpause guard set is:
- `Playback(Stop)` — user explicitly killed playback
- `Playback(Pause)` — user explicitly held playback
- `Playback(Resume)` — re-resolves and re-plays via `resolve::play`; old paused mpv is replaced
- `LiveStation(_)`, `Podcast(_)`, `Programme(_)`) — a new mpv process is started by the play path; old paused mpv is replaced

All other resolved commands (`Search`, `NowPlaying`, `Playback(VolumeUp/VolumeDown/Next/Previous)`) SHALL trigger the implicit unpause.

#### Scenario: Implicit unpause runs after Search command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Search("documentaries about space")`
- **AND** `/listening/start` was called earlier (audio was paused)
- **THEN** the orchestrator runs the search and any TTS readback
- **AND** calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the `/listen` response is returned to the satellite

#### Scenario: Implicit unpause is skipped after Stop command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `Playback(Stop)`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the stop via `resolve::stop()`
- **AND** does NOT call `resolve::unpause()`
- **AND** playback remains stopped

#### Scenario: Implicit unpause is skipped after a new Play command

- **WHEN** the satellite POSTs to `/listen` with audio that resolves to `LiveStation("bbc_radio_fourfm")`
- **AND** `/listening/start` was called earlier
- **THEN** the orchestrator executes the play via `resolve::play()`
- **AND** does NOT call `resolve::unpause()`
- **AND** the new playback starts via the normal `/play` path

#### Scenario: Implicit unpause failure is logged and swallowed

- **WHEN** the orchestrator calls `resolve::unpause()` at the tail of `post_listen`
- **AND** the resolver is unreachable or returns a non-2xx response
- **THEN** the orchestrator logs a warning at WARN level including the resolver error
- **AND** does NOT change the `/listen` response shape or status
- **AND** the `/listen` response still returns the resolved-command result with `ok: true`
- **AND** audio remains in its paused state (user-recoverable via a subsequent voice command)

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