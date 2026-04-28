## 1. Pre-flight audio spike (vm)

- [ ] 1.1 SSH to the dev VM and inspect audio hardware: `ls /dev/snd 2>&1`, `aplay -l 2>&1`, `cat /proc/asound/cards 2>&1`. Capture the output.
- [ ] 1.2 Build a throwaway resolver image variant locally that adds `apt-get install -y mpv` to the slice-6 Containerfile. Tag as `localhost/radiobox-resolver:spike-<date>`.
- [ ] 1.3 Run the spike image with `--device /dev/snd` (or skip if `/dev/snd` is absent on the host) and execute `mpv --ao=alsa --no-video <a small public mp3 URL>` inside the container. Capture mpv's startup output and exit code.
- [ ] 1.4 Run the same spike image with `mpv --ao=null --no-video <a small public mp3 URL>` and verify mpv reaches `idle-active=false` (playback "started") even with no audio sink.
- [ ] 1.5 Decide the dev-VM default for `RADIOBOX_AUDIO_OUT`. Recommend `null` if (1.3) fails or requires more than ~30 minutes of guest-side config; recommend `alsa` if (1.3) plays sound. Record the decision in a one-paragraph note appended to `design.md` under "Open Questions → Q1 (spike)".
- [ ] 1.6 Update `proposal.md` and `specs/resolver-packaging/spec.md` if the recorded default differs from `null` (the proposal's tentative default).

## 2. Resolver — mpv runtime in the image (laptop)

- [ ] 2.1 Edit `resolver/Containerfile`: add `RUN apt-get update && apt-get install -y --no-install-recommends mpv && rm -rf /var/lib/apt/lists/*` to the runtime stage. Update the Containerfile's leading comment block to record the bundled mpv version.
- [ ] 2.2 Add a build-time check at the end of the runtime stage: `RUN mpv --version`. The build fails if mpv is missing.
- [ ] 2.3 Build the updated image locally with `bash deploy/satellite/build-and-push-resolver.sh`. Confirm the image includes `mpv` (`podman run --rm <tag> command -v mpv` returns `/usr/bin/mpv`).
- [ ] 2.4 Inspect the image-size delta against the slice-6 image with `podman image inspect`. Document the delta in the Containerfile comment header.

## 3. Resolver — playback module (laptop)

- [ ] 3.1 Add `resolver/src/playback.ts` (replace or extend the existing slice-6 stub). Export `startPlayback(contentRef, audioOut)`, `pausePlayback()`, `stopPlayback()`, `getState()`. Internally manages a single mpv child process and a JSON IPC connection on `/tmp/mpv-ipc.sock`.
- [ ] 3.2 Implement child-process lifecycle: `child_process.spawn('mpv', [...args])` with `--no-video`, `--idle=once`, `--input-ipc-server=/tmp/mpv-ipc.sock`, `--ao=<RADIOBOX_AUDIO_OUT>`, the resolved stream URL as the final positional argument, and (for tier-3) `--http-header-fields=Cookie: <jar>`.
- [ ] 3.3 Implement JSON IPC client: connect to the IPC socket once mpv has created it (poll with bounded retries), subscribe to `pause`, `idle-active`, `playback-time`, `duration`, `eof-reached`, and `media-title` via `observe_property`. Maintain an internal state machine.
- [ ] 3.4 Implement state derivation: map (pause, idle-active, child-pid alive, observed-time-progress) → one of `loading|playing|paused|stopped|error|idle`. Expose via `getState()`.
- [ ] 3.5 Implement the spawn-to-playing 15s timeout: if mpv hasn't reported `idle-active=false` by the deadline, kill it (SIGTERM, then SIGKILL after 2s grace) and transition state to `error` with `reason: "playback_failed_to_start"`.
- [ ] 3.6 Implement the stalled-stream 30s timeout: if `playback-time` does not advance while state is `playing`, kill mpv and transition state to `error` with `reason: "playback_stalled"`.
- [ ] 3.7 Install a `SIGCHLD` handler (or attach `'exit'` handler to the spawned child) to capture unexpected mpv exits. Transition state to `error` with `reason: "playback_exited"` and the captured exit code in the message.
- [ ] 3.8 Implement single-instance enforcement: when `startPlayback` is called and a prior mpv child is alive, kill it (SIGTERM 2s grace, SIGKILL) before spawning the new one. State transitions through `loading`.
- [ ] 3.9 Implement cookie-jar lookup: extract the existing `getCookieHeader()` helper from `resolver/src/resolveRoute.ts` into a shared module `resolver/src/cookieJar.ts`. Have both `playback.ts` and the legacy `/resolve` path call it.
- [ ] 3.10 Validate `RADIOBOX_AUDIO_OUT` at module init: accept `alsa` or `null`; on any other value, throw a typed error and let it propagate to the resolver's startup so the process exits non-zero.

## 4. Resolver — playback HTTP routes (laptop)

- [ ] 4.1 Add `resolver/src/playRoute.ts` registering `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` on the existing Fastify app.
- [ ] 4.2 `POST /play`: validate body shape (`{ kind, name }`); on invalid body return 400 with `error.kind: "validation"`. On valid body call `startPlayback(contentRef)` and return 200 with `{ state, title, tier, started_at }` once mpv reports `playing`. On internal resolution failure map to the existing `ResolverError` envelope.
- [ ] 4.3 `POST /pause` and `POST /stop`: call the corresponding `playback.ts` functions; return 200 with `{ state, ... }`. If no mpv is running, return 200 with `state: "idle"` (idempotent).
- [ ] 4.4 `GET /state`: return 200 with the current state object. Always returns 200 — state-machine values describe the situation.
- [ ] 4.5 Verify no playback endpoint returns `stream_url` in its response body. Add a Fastify response-validation hook that strips/rejects `stream_url` from any `/play|/pause|/stop|/state` response (defence-in-depth against accidental regressions).
- [ ] 4.6 Register the new route module in `resolver/src/index.ts` alongside the existing slice-6 routes.

## 5. Resolver — tests (laptop)

- [ ] 5.1 Add `resolver/tests/playback.test.ts`: stub `child_process.spawn` and the IPC socket, drive the state-machine transitions (`loading` → `playing` → `paused` → `playing` → `stopped` → `idle`) and assert each one.
- [ ] 5.2 Add tests for the spawn-to-playing timeout (no `idle-active=false` event within 15s → `error/playback_failed_to_start`).
- [ ] 5.3 Add tests for the stalled-stream timeout (no `playback-time` progress within 30s → `error/playback_stalled`).
- [ ] 5.4 Add tests for unexpected mpv exit (synthetic exit event → `error/playback_exited`).
- [ ] 5.5 Add tests for single-instance enforcement: a second `startPlayback` while a child is alive must result in exactly one mpv child after the transition.
- [ ] 5.6 Add `resolver/tests/playRoute.test.ts`: in-process Fastify boot (mirroring `resolver/tests/resolve.test.ts`'s helper from slice 6), POST `/play` with stubbed `playback.ts`, assert response shape including the no-`stream_url` invariant.
- [ ] 5.7 Add tests for the validation branch (`/play` with an empty body → 400) and the idempotent-stop branch (`/stop` with no playback active → 200 idle).
- [ ] 5.8 Add a tier-3-cookies integration test: stub the Playwright cookie jar, call `startPlayback({kind:"on_demand", name:"<exclusive>"})`, assert mpv was spawned with `--http-header-fields=Cookie: …` containing the expected cookie names.
- [ ] 5.9 Run `cd resolver && npm test` and confirm all unit tests pass.

## 6. Resolver — Quadlet device passthrough and env (satellite)

- [ ] 6.1 Edit `deploy/satellite/quadlets/radiobox-resolver.container`: add `AddDevice=/dev/snd`. Update the leading comment block to note the slice-7 addition.
- [ ] 6.2 Edit `deploy/satellite/provision-guest.sh` to write `RADIOBOX_AUDIO_OUT=<spike-default>` into `/etc/radiobox/resolver.env` (using the value recorded in 1.5/1.6).
- [ ] 6.3 Re-run `bash deploy/satellite/build-and-push-resolver.sh` and `bash deploy/satellite/setup.sh` against the dev VM. Confirm the resolver Quadlet on the guest contains `AddDevice=/dev/snd` and `/etc/radiobox/resolver.env` contains the env knob.
- [ ] 6.4 Confirm `podman inspect radiobox-resolver --format '{{.HostConfig.Devices}}'` lists `/dev/snd` (or the Podman-tolerated equivalent if the host has none).
- [ ] 6.5 Re-run `deploy/satellite/tests/idempotency.sh` and confirm the second run is a no-op.

## 7. Verifier probes (satellite)

- [ ] 7.1 Add a probe to `deploy/satellite/verify.sh` asserting `podman exec radiobox-resolver command -v mpv` returns a non-empty path.
- [ ] 7.2 Add a probe asserting `/etc/containers/systemd/radiobox-resolver.container` contains `AddDevice=/dev/snd`.
- [ ] 7.3 Add an end-to-end smoke probe: `curl -sf -X POST http://127.0.0.1:3000/play -H 'content-type: application/json' -d '{"kind":"live_radio","name":"radio4"}'` returns 200 with `state: "playing"`, `tier: "tier2"`, and no `stream_url` field.
- [ ] 7.4 Add a follow-up probe: `curl -sf http://127.0.0.1:3000/state` returns 200 with `state: "playing"`.
- [ ] 7.5 Add a transition probe: `curl -sf -X POST http://127.0.0.1:3000/pause` then `curl -sf http://127.0.0.1:3000/state` reports `state: "paused"`. Then `curl -sf -X POST http://127.0.0.1:3000/stop` then `curl -sf http://127.0.0.1:3000/state` reports `state: "idle"`.
- [ ] 7.6 Update probe failure messages to point at `journalctl -u radiobox-resolver.service -n 50` and `podman logs radiobox-resolver`.
- [ ] 7.7 Remove any probes that asserted the slice-2 SOCKS shim was reachable.

## 8. Orchestrator — resolver-client extension (laptop)

- [ ] 8.1 Edit `crates/radiobox-orchestrator/src/resolve.rs`: add `play(cfg, content_type, name)`, `pause(cfg)`, `stop(cfg)`, `state(cfg)` methods alongside the existing `resolve()`. Each posts/gets the corresponding resolver endpoint and parses the response into a strongly-typed struct (`PlaybackEnvelope { state, title, tier?, source?, position_s?, duration_s?, started_at? }`).
- [ ] 8.2 Reuse the slice-6 `ResolverError` enum verbatim. The new methods map non-2xx responses through the same `ResolverErrorBody` parsing path.
- [ ] 8.3 Add a `RADIOBOX_DRY_RUN` env-var check at the top of each new method. When `true`, return a synthetic `PlaybackEnvelope { state: "playing", title: "<dry-run>", … }` without making the HTTP call.
- [ ] 8.4 Update `crates/radiobox-orchestrator/src/config.rs`: read `RADIOBOX_DRY_RUN` (default `false`), expose via `Config::dry_run`. Remove `RADIOBOX_PLAYBACK_TARGET` from the config (and reject it at startup with a clear "removed; use RADIOBOX_DRY_RUN=true" error).
- [ ] 8.5 Run `cargo build -p radiobox-orchestrator` and confirm the new methods compile.

## 9. Orchestrator — MCP handler rewrites (laptop)

- [ ] 9.1 Edit `crates/radiobox-orchestrator/src/http.rs`: rewrite `play_live_radio`/`play_podcast`/`play_programme` MCP handlers to call `resolve::play()` instead of the deleted playback-target path. Build the MCP envelope from the resolver's response.
- [ ] 9.2 Rewrite `playback_control`: route `pause` to `resolve::pause()`, `stop` to `resolve::stop()`. Map `resume` to a fresh `resolve::play()` against the last-played `content_ref` (track this in the orchestrator's `last_playback` state).
- [ ] 9.3 Rewrite `now_playing`: call `resolve::state()` and return the body in the MCP envelope. Drop any reference to `tier3` browser-state branching (state always comes from the resolver now).
- [ ] 9.4 Strip `stream_url` from every MCP handler's response envelope. Grep for `stream_url` across `http.rs` and confirm no production code references it.
- [ ] 9.5 Update `crates/radiobox-orchestrator/src/server.rs` and `lib.rs` to remove the `mod playback` declaration.

## 10. Orchestrator — deletions (laptop)

- [ ] 10.1 Delete `crates/radiobox-orchestrator/src/playback.rs`.
- [ ] 10.2 Delete `crates/radiobox-orchestrator/src/playback/local_mpv.rs`.
- [ ] 10.3 Delete `crates/radiobox-orchestrator/src/playback/vm_mpv.rs`.
- [ ] 10.4 Delete `crates/radiobox-orchestrator/src/playback/dry_run.rs` and the now-empty `crates/radiobox-orchestrator/src/playback/` directory.
- [ ] 10.5 Drop crates from `crates/radiobox-orchestrator/Cargo.toml` that were only used by the deleted DASH-parsing path. Run `cargo build --release` and confirm the binary is smaller and builds clean.
- [ ] 10.6 `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|RADIOBOX_PLAYBACK_TARGET\|SOCKS_PROXY' crates/` and remove any remaining references in production code (test/migration stubs only allowed if needed for transitional assertions).

## 11. Orchestrator — tests (laptop)

- [ ] 11.1 Update `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs`: stub the resolver's `/play`/`/pause`/`/stop`/`/state` instead of `/resolve` for happy-path assertions. Keep existing `/resolve` stubs for resolver-error-mapping tests.
- [ ] 11.2 Add a contract assertion: every MCP envelope response from `play_*`/`now_playing`/`playback_control` contains no `stream_url` field at any nesting level (use serde_json walk).
- [ ] 11.3 Update `crates/radiobox-orchestrator/tests/level4_e2e.rs` and `level4_http_e2e.rs`: remove URL-presence assertions; replace with `state`-presence assertions. Spin up the stubbed resolver `/play` endpoint instead of stubbing the playback target.
- [ ] 11.4 Update `crates/radiobox-orchestrator/tests/mcp_contract.rs`: drop `stream_url` from every envelope assertion; update `now_playing.result.source` assertions to expect a tier name (not a URL).
- [ ] 11.5 Delete any orchestrator tests whose entire purpose was asserting the deleted playback-target behaviour (`tests/level0_resolver.rs`, `tests/level3_cli.rs`, etc., as applicable — read each before deleting).
- [ ] 11.6 Run `cargo test -p radiobox-orchestrator` and confirm all remaining tests are green.

## 12. SOCKS shim retirement (laptop, satellite)

- [ ] 12.1 Identify the slice-2 SOCKS proxy unit/Quadlet (search `deploy/satellite/quadlets/` and `deploy/satellite/setup.sh` for a `socks` or proxy-related unit). If it lives as its own `.container`, delete the file and remove the install step from `provision-guest.sh`.
- [ ] 12.2 Identify the laptop-side `ssh -L`-based LocalMpv tunnel script (search `deploy/` and the repo root). Delete it.
- [ ] 12.3 Update `provision-guest.sh` to remove the legacy SOCKS unit/container/image from the guest on next provision (mirror the slice-6 vm-service-removal pattern).
- [ ] 12.4 Update `deploy/satellite/README.md`: remove any "to play locally on the laptop, run `ssh -L …`" instructions; replace with a one-line note that audio plays inside the resolver container after slice 7.
- [ ] 12.5 Run `bash deploy/satellite/setup.sh` against the dev VM and confirm the legacy SOCKS unit/container is removed.

## 13. Live VM validation (vm)

- [ ] 13.1 Run `bash deploy/satellite/build-and-push-resolver.sh` and `bash deploy/satellite/build-and-push-orchestrator.sh`.
- [ ] 13.2 Run `bash deploy/satellite/setup.sh` against the dev VM. Confirm clean exit and no errors related to the new playback surface.
- [ ] 13.3 Run `bash deploy/satellite/verify.sh`. All probes (slice-2/3/4/5/6 plus the new slice-7 playback probes) pass.
- [ ] 13.4 From the laptop, `radiobox status`. Expect `orchestrator: ok`, `resolver: reachable`, `ollama: <reachable|unreachable>`. No reference to a playback target.
- [ ] 13.5 From the laptop, `radiobox play radio4`. Expect the orchestrator to delegate to the resolver, mpv to spawn inside the resolver container, and the response to report `state: "playing"`. With `RADIOBOX_AUDIO_OUT=null` (dev VM), no audio is produced — assert via `podman exec radiobox-resolver pgrep mpv` returning a PID.
- [ ] 13.6 `radiobox now-playing` (or the equivalent CLI) reports `state: "playing"`, `title: "Radio 4"`, `source: "tier2"`. No `stream_url` in the output.
- [ ] 13.7 `radiobox pause`, then `radiobox now-playing` reports `state: "paused"`. `radiobox resume` (or `radiobox play radio4` again) reports `state: "playing"`. `radiobox stop` reports `state: "stopped"` then `state: "idle"`.
- [ ] 13.8 `radiobox play <a known podcast>` runs Tier 1 → resolver `/play` → mpv. Assert `state: "playing"`, `source: "tier1"`.
- [ ] 13.9 `radiobox play "Desert Island Discs"` runs Tier 3 → Tier 2 → mpv. Assert `state: "playing"`, `source: "tier3"`.
- [ ] 13.10 `radiobox play <a BBC Sounds exclusive>` succeeds end-to-end. Assert `state: "playing"`. Verify mpv was spawned with `--http-header-fields=Cookie:` (inspect via `podman exec radiobox-resolver ps auxww`).
- [ ] 13.11 Simulate Gluetun down: `sudo systemctl stop radiobox-gluetun.service`. Run `radiobox play radio4`. Confirm the orchestrator MCP envelope has `error.kind: "resolver_unreachable"` (resolver is BindsTo'd to Gluetun). Restart Gluetun and confirm the resolver recovers within 30s.
- [ ] 13.12 Simulate browser down: `sudo systemctl stop radiobox-bbc-chromium.service`. Run `radiobox play "Desert Island Discs"`. Confirm `error.kind: "browser_unavailable"`. Restart browser and confirm Tier 3 recovers without resolver restart.
- [ ] 13.13 Kill the resolver container with `sudo podman kill radiobox-resolver` while playback is active. Confirm the mpv child does NOT outlive the container (no orphan processes on the host: `pgrep mpv | xargs ps` returns nothing). Confirm the systemd unit auto-restarts within 30s.
- [ ] 13.14 Run `deploy/push-resolver.sh` with a deliberate code change. Confirm the change is visible in `/health` after the push and that an in-progress playback restarts cleanly.

## 14. Documentation (laptop)

- [ ] 14.1 Update `TODO.md` Current Progress: mark slice 7 done; record the spike outcome (`RADIOBOX_AUDIO_OUT` default for dev VM) and the SOCKS-shim retirement.
- [ ] 14.2 Update `DESIGN.md` Current state: replace any references to `RADIOBOX_PLAYBACK_TARGET`, `LocalMpv`, `VmMpv`, or laptop-side mpv playback. Note that mpv runs inside the resolver and that the orchestrator holds no URLs.
- [ ] 14.3 Update `CLAUDE.md` if it references `RADIOBOX_PLAYBACK_TARGET` or the SOCKS tunnel. Likely no change needed.
- [ ] 14.4 Update `deploy/satellite/README.md`: document the new `/play`/`/pause`/`/stop`/`/state` resolver endpoints, the `RADIOBOX_AUDIO_OUT` env knob, and the absence of any laptop-side audio path.
- [ ] 14.5 Update `resolver/README.md` (if present) to document the playback surface and mpv lifecycle.

## 15. Spec sync

- [ ] 15.1 After implementation and live validation, run the OpenSpec archive workflow to merge the deltas in `openspec/changes/resolver-owns-playback/specs/` into `openspec/specs/`.
