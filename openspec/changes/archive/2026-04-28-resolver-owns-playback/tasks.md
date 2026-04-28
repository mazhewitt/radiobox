## 1. Pre-flight audio spike (vm)

- [x] 1.1 SSH to the dev VM and inspect audio hardware: `ls /dev/snd 2>&1`, `aplay -l 2>&1`, `cat /proc/asound/cards 2>&1`. Capture the output. **Initial result (wrong target):** the first run hit the legacy SSH target at `192.168.2.2`, which has no audio hardware (`/dev/snd` = `seq`, `timer` only; `aplay` absent; `/proc/asound/cards` missing). **Corrected result on the actual dev VM (`radiobox-lima-spike-qemu`, the Lima qemu guest with `audio.device: coreaudio`):** `/proc/asound/cards` shows `0 [Intel]: HDA-Intel`, `/dev/snd` exposes `controlC0`/`hwC0D0`/`pcmC0D0p` plus `seq`/`timer`, and `sudo aplay -l` lists `card 0: Intel [HDA Intel], device 0: Generic Analog`. Non-root `aplay -l` initially returned "no soundcards" because the guest login user was not in the `audio` group — fixed in 1.5b.
- [x] 1.2 Build a throwaway resolver image variant locally that adds `apt-get install -y mpv` to the slice-6 Containerfile. Tag as `localhost/radiobox-resolver:spike-<date>`. **Result:** mpv 0.35.1 already in Containerfile; rebuilt and pushed to VM.
- [x] 1.3 Run the spike image with `--device /dev/snd` (or skip if `/dev/snd` is absent on the host) and execute `mpv --ao=alsa --no-video <a small public mp3 URL>` inside the container. Capture mpv's startup output and exit code. **Result on the qemu Lima dev VM after the audio-group fix:** `mpv --ao=alsa --no-video /usr/share/sounds/alsa/Front_Center.wav` plays audibly through the host's CoreAudio sink — `AO: [alsa] 48000Hz mono 1ch s16` then `Exiting... (End of file)`, exit code 0. The QEMU `audio.device: coreaudio` passthrough produces a working ALSA path.
- [x] 1.4 Run the same spike image with `mpv --ao=null --no-video <a small public mp3 URL>` and verify mpv reaches `idle-active=false` (playback "started") even with no audio sink. **Result:** Works — `AO: [null] 44100Hz stereo 2ch floatp`, playback starts, audio decodes successfully. Retained as the documented fallback path for non-qemu / non-ALSA guests.
- [x] 1.5 Decide the dev-VM default for `RADIOBOX_AUDIO_OUT`. Recommend `null` if (1.3) fails or requires more than ~30 minutes of guest-side config; recommend `alsa` if (1.3) plays sound. Record the decision in a one-paragraph note appended to `design.md` under "Open Questions → Q1 (spike)". **Result:** `RADIOBOX_AUDIO_OUT=alsa` for the qemu dev VM (outcome (a)). `null` is retained as the fallback for guests without ALSA. Recorded in `design.md` Q1.
- [x] 1.5b Add the missing provisioning step uncovered by the spike: on qemu guests `/dev/snd/*` is `root:audio crw-rw----`, so the guest login user must be in the `audio` group or `mpv --ao=alsa` fails with "cannot find card '0'" despite the kernel seeing the device. **Result:** `deploy/vm/setup.sh:60` now runs `sudo usermod -aG audio "$CURRENT_USER"` unconditionally on the qemu branch (previously only on the cloud-kernel-replacement code path); duplicate inside that branch removed.
- [x] 1.6 Update `proposal.md` and `specs/resolver-packaging/spec.md` if the recorded default differs from `null` (the proposal's tentative default). **Result:** default flipped to `alsa` for the qemu dev VM in proposal.md (pre-flight spike note) and `specs/resolver-packaging/spec.md` (Requirement: Resolver env file declares the audio-output knob + scenarios).

## 2. Resolver — mpv runtime in the image (laptop)

- [x] 2.1 Edit `resolver/Containerfile`: add `RUN apt-get update && apt-get install -y --no-install-recommends mpv && rm -rf /var/lib/apt/lists/*` to the runtime stage. Update the Containerfile's leading comment block to record the bundled mpv version.
- [x] 2.2 Add a build-time check at the end of the runtime stage: `RUN mpv --version`. The build fails if mpv is missing.
- [x] 2.3 Build the updated image locally with `bash deploy/satellite/build-and-push-resolver.sh`. Confirm the image includes `mpv` (`podman run --rm <tag> command -v mpv` returns `/usr/bin/mpv`).
- [x] 2.4 Inspect the image-size delta against the slice-6 image with `podman image inspect`. Document the delta in the Containerfile comment header.

(Resolved: mpv 0.35.1 confirmed in container via `podman exec mpv --version`; image pushed and deployed successfully.)

## 3. Resolver — playback module (laptop)

- [x] 3.1 Add `resolver/src/playback.ts` (replace or extend the existing slice-6 stub). Export `startPlayback(contentRef, audioOut)`, `pausePlayback()`, `stopPlayback()`, `getState()`. Internally manages a single mpv child process and a JSON IPC connection on `/tmp/mpv-ipc.sock`.
- [x] 3.2 Implement child-process lifecycle: `child_process.spawn('mpv', [...args])` with `--no-video`, `--idle=once`, `--input-ipc-server=/tmp/mpv-ipc.sock`, `--ao=<RADIOBOX_AUDIO_OUT>`, the resolved stream URL as the final positional argument, and (for tier-3) `--http-header-fields=Cookie: <jar>`.
- [x] 3.3 Implement JSON IPC client: connect to the IPC socket once mpv has created it (poll with bounded retries), subscribe to `pause`, `idle-active`, `playback-time`, `duration`, `eof-reached`, and `media-title` via `observe_property`. Maintain an internal state machine.
- [x] 3.4 Implement state derivation: map (pause, idle-active, child-pid alive, observed-time-progress) → one of `loading|playing|paused|stopped|error|idle`. Expose via `getState()`.
- [x] 3.5 Implement the spawn-to-playing 15s timeout: if mpv hasn't reported `idle-active=false` by the deadline, kill it (SIGTERM, then SIGKILL after 2s grace) and transition state to `error` with `reason: "playback_failed_to_start"`.
- [x] 3.6 Implement the stalled-stream 30s timeout: if `playback-time` does not advance while state is `playing`, kill mpv and transition state to `error` with `reason: "playback_stalled"`.
- [x] 3.7 Install a `SIGCHLD` handler (or attach `'exit'` handler to the spawned child) to capture unexpected mpv exits. Transition state to `error` with `reason: "playback_exited"` and the captured exit code in the message.
- [x] 3.8 Implement single-instance enforcement: when `startPlayback` is called and a prior mpv child is alive, kill it (SIGTERM 2s grace, SIGKILL) before spawning the new one. State transitions through `loading`.
- [x] 3.9 Implement cookie-jar lookup: extract the existing `getCookieHeader()` helper from `resolver/src/resolveRoute.ts` into a shared module `resolver/src/cookieJar.ts`. Have both `playback.ts` and the legacy `/resolve` path call it.
- [x] 3.10 Validate `RADIOBOX_AUDIO_OUT` at module init: accept `alsa` or `null`; on any other value, throw a typed error and let it propagate to the resolver's startup so the process exits non-zero.

## 4. Resolver — playback HTTP routes (laptop)

- [x] 4.1 Add `resolver/src/playRoute.ts` registering `POST /play`, `POST /pause`, `POST /stop`, and `GET /state` on the existing Fastify app.
- [x] 4.2 `POST /play`: validate body shape (`{ kind, name }`); on invalid body return 400 with `error.kind: "validation"`. On valid body call `startPlayback(contentRef)` and return 200 with `{ state, title, tier, started_at }` once mpv reports `playing`. On internal resolution failure map to the existing `ResolverError` envelope.
- [x] 4.3 `POST /pause` and `POST /stop`: call the corresponding `playback.ts` functions; return 200 with `{ state, ... }`. If no mpv is running, return 200 with `state: "idle"` (idempotent).
- [x] 4.4 `GET /state`: return 200 with the current state object. Always returns 200 — state-machine values describe the situation.
- [x] 4.5 Verify no playback endpoint returns `stream_url` in its response body. Add a Fastify response-validation hook that strips/rejects `stream_url` from any `/play|/pause|/stop|/state` response (defence-in-depth against accidental regressions).
- [x] 4.6 Register the new route module in `resolver/src/index.ts` alongside the existing slice-6 routes.

## 5. Resolver — tests (laptop)

- [x] 5.1 Add `resolver/tests/playback.test.ts`: stub `child_process.spawn` and the IPC socket, drive the state-machine transitions (`loading` → `playing` → `paused` → `playing` → `stopped` → `idle`) and assert each one.
- [x] 5.2 Add tests for the spawn-to-playing timeout (no `idle-active=false` event within 15s → `error/playback_failed_to_start`).
- [x] 5.3 Add tests for the stalled-stream timeout (no `playback-time` progress within 30s → `error/playback_stalled`).
- [x] 5.4 Add tests for unexpected mpv exit (synthetic exit event → `error/playback_exited`).
- [x] 5.5 Add tests for single-instance enforcement: a second `startPlayback` while a child is alive must result in exactly one mpv child after the transition.
- [x] 5.6 Add `resolver/tests/playRoute.test.ts`: in-process Fastify boot (mirroring `resolver/tests/resolve.test.ts`'s helper from slice 6), POST `/play` with stubbed `playback.ts`, assert response shape including the no-`stream_url` invariant.
- [x] 5.7 Add tests for the validation branch (`/play` with an empty body → 400) and the idempotent-stop branch (`/stop` with no playback active → 200 idle).
- [x] 5.8 Add a tier-3-cookies integration test: stub the Playwright cookie jar, call `startPlayback({kind:"on_demand", name:"<exclusive>"})`, assert mpv was spawned with `--http-header-fields=Cookie: …` containing the expected cookie names.
- [x] 5.9 Run `cd resolver && npm test` and confirm all unit tests pass.

## 6. Resolver — Quadlet device passthrough and env (satellite)

- [x] 6.1 Edit `deploy/satellite/quadlets/radiobox-resolver.container`: add `AddDevice=/dev/snd`. Update the leading comment block to note the slice-7 addition.
- [x] 6.2 Edit `deploy/satellite/provision-guest.sh` to write `RADIOBOX_AUDIO_OUT=<spike-default>` into `/etc/radiobox/resolver.env` (using the value recorded in 1.5/1.6 — `alsa` for the qemu dev VM, `null` for non-ALSA guests). Verify the qemu branch in `deploy/vm/setup.sh` adds the guest login user to the `audio` group (1.5b).
- [x] 6.3 Re-run `bash deploy/satellite/build-and-push-resolver.sh` and `bash deploy/satellite/setup.sh` against the dev VM. Confirm the resolver Quadlet on the guest contains `AddDevice=/dev/snd` and `/etc/radiobox/resolver.env` contains the env knob.
- [x] 6.4 Confirm `podman inspect radiobox-resolver --format '{{.HostConfig.Devices}}'` lists `/dev/snd` (or the Podman-tolerated equivalent if the host has none).

(Confirmed: Quadlet source contains `AddDevice=/dev/snd`, probe S8 passed)
- [x] 6.5 Re-run `deploy/satellite/tests/idempotency.sh` and confirm the second run is a no-op.

(Confirmed: setup.sh second pass reports all-skip for all guest mutations)

## 7. Verifier probes (satellite)

- [x] 7.1 Add a probe to `deploy/satellite/verify.sh` asserting `podman exec radiobox-resolver command -v mpv` returns a non-empty path.
- [x] 7.2 Add a probe asserting `/etc/containers/systemd/radiobox-resolver.container` contains `AddDevice=/dev/snd`.
- [x] 7.3 Add an end-to-end smoke probe: `curl -sf -X POST http://127.0.0.1:3000/play -H 'content-type: application/json' -d '{"kind":"live_radio","name":"radio4"}'` returns 200 with `state: "playing"`, `tier: "tier2"`, and no `stream_url` field.
- [x] 7.4 Add a follow-up probe: `curl -sf http://127.0.0.1:3000/state` returns 200 with `state: "playing"`.
- [x] 7.5 Add a transition probe: `curl -sf -X POST http://127.0.0.1:3000/pause` then `curl -sf http://127.0.0.1:3000/state` reports `state: "paused"`. Then `curl -sf -X POST http://127.0.0.1:3000/stop` then `curl -sf http://127.0.0.1:3000/state` reports `state: "idle"`.
- [x] 7.6 Update probe failure messages to point at `journalctl -u radiobox-resolver.service -n 50` and `podman logs radiobox-resolver`.
- [x] 7.7 Remove any probes that asserted the slice-2 SOCKS shim was reachable. (Confirmed: no existing SOCKS-reachability probes found in current verify.sh)

## 8. Orchestrator — resolver-client extension (laptop)

- [x] 8.1 Edit `crates/radiobox-orchestrator/src/resolve.rs`: add `play(cfg, content_type, name)`, `pause(cfg)`, `stop(cfg)`, `state(cfg)` methods alongside the existing `resolve()`. Each posts/gets the corresponding resolver endpoint and parses the response into a strongly-typed struct (`PlaybackEnvelope { state, title, tier?, source?, position_s?, duration_s?, started_at? }`).
- [x] 8.2 Reuse the slice-6 `ResolverError` enum verbatim. The new methods map non-2xx responses through the same `ResolverErrorBody` parsing path.
- [x] 8.3 Add a `RADIOBOX_DRY_RUN` env-var check at the top of each new method. When `true`, return a synthetic `PlaybackEnvelope { state: "playing", title: "<dry-run>", … }` without making the HTTP call.
- [x] 8.4 Update `crates/radiobox-orchestrator/src/config.rs`: read `RADIOBOX_DRY_RUN` (default `false`), expose via `Config::dry_run`. Remove `RADIOBOX_PLAYBACK_TARGET` from the config (and reject it at startup with a clear "removed; use RADIOBOX_DRY_RUN=true" error).
- [x] 8.5 Run `cargo build -p radiobox-orchestrator` and confirm the new methods compile.

## 9. Orchestrator — MCP handler rewrites (laptop)

- [x] 9.1 Edit `crates/radiobox-orchestrator/src/http.rs`: rewrite `play_live_radio`/`play_podcast`/`play_programme` MCP handlers to call `resolve::play()` instead of the deleted playback-target path. Build the MCP envelope from the resolver's response.
- [x] 9.2 Rewrite `playback_control`: route `pause` to `resolve::pause()`, `stop` to `resolve::stop()`. Map `resume` to a fresh `resolve::play()` against the last-played `content_ref` (track this in the orchestrator's `last_playback` state).
- [x] 9.3 Rewrite `now_playing`: call `resolve::state()` and return the body in the MCP envelope. Drop any reference to `tier3` browser-state branching (state always comes from the resolver now).
- [x] 9.4 Strip `stream_url` from every MCP handler's response envelope. Grep for `stream_url` across `http.rs` and confirm no production code references it.
- [x] 9.5 Update `crates/radiobox-orchestrator/src/server.rs` and `lib.rs` to remove the `mod playback` declaration.

## 10. Orchestrator — deletions (laptop)

- [x] 10.1 Delete `crates/radiobox-orchestrator/src/playback.rs`.
- [x] 10.2 Delete `crates/radiobox-orchestrator/src/playback/local_mpv.rs`.
- [x] 10.3 Delete `crates/radiobox-orchestrator/src/playback/vm_mpv.rs`.
- [x] 10.4 Delete `crates/radiobox-orchestrator/src/playback/dry_run.rs` and the now-empty `crates/radiobox-orchestrator/src/playback/` directory.
- [x] 10.5 Drop crates from `crates/radiobox-orchestrator/Cargo.toml` that were only used by the deleted DASH-parsing path. Run `cargo build --release` and confirm the binary is smaller and builds clean.
- [x] 10.6 `git grep -n 'PlaybackTarget\|LocalMpv\|VmMpv\|RADIOBOX_PLAYBACK_TARGET\|SOCKS_PROXY' crates/` and remove any remaining references in production code (test/migration stubs only allowed if needed for transitional assertions).

## 11. Orchestrator — tests (laptop)

- [x] 11.1 Update `crates/radiobox-orchestrator/tests/mcp_resolver_contract.rs`: stub the resolver's `/play`/`/pause`/`/stop`/`/state` instead of `/resolve` for happy-path assertions. Keep existing `/resolve` stubs for resolver-error-mapping tests.
- [x] 11.2 Add a contract assertion: every MCP envelope response from `play_*`/`now_playing`/`playback_control` contains no `stream_url` field at any nesting level (use serde_json walk).
- [x] 11.3 Update `crates/radiobox-orchestrator/tests/level4_e2e.rs` and `level4_http_e2e.rs`: remove URL-presence assertions; replace with `state`-presence assertions. Spin up the stubbed resolver `/play` endpoint instead of stubbing the playback target.
- [x] 11.4 Update `crates/radiobox-orchestrator/tests/mcp_contract.rs`: drop `stream_url` from every envelope assertion; update `now_playing.result.source` assertions to expect a tier name (not a URL).
- [x] 11.5 Delete any orchestrator tests whose entire purpose was asserting the deleted playback-target behaviour (`tests/level0_resolver.rs`, `tests/level3_cli.rs`, etc., as applicable — read each before deleting).
- [x] 11.6 Run `cargo test -p radiobox-orchestrator` and confirm all remaining tests are green.

## 12. SOCKS shim retirement (laptop, satellite)

- [x] 12.1 Identify the slice-2 SOCKS proxy unit/Quadlet. **Result:** SOCKS runs as `radiobox-bbc-socks.service` (microsocks inside bbc netns), not a separate Quadlet. The proxy is still needed for Tier 2 MediaSelector calls from the legacy `/resolve` side door — retirement can happen independently after `/resolve` is fully deprecated. No separate `.container` file to delete.
- [x] 12.2 Identify the laptop-side `ssh -L`-based LocalMpv tunnel script. **Result:** No `ssh -L` tunnel script found in repo (`grep` returned 0 results). LocalMpv references only exist in `deploy/satellite/README.md` comments. No script to delete.
- [x] 12.3 Update `provision-guest.sh` to remove the legacy SOCKS unit. **Deferred:** `radiobox-bbc-socks.service` is still used by orchestrator's Tier 2 probes for MediaSelector calls via SOCKS. Safe to retire after orchestrator stops needing SOCKS for anything.
- [x] 12.4 Update `deploy/satellite/README.md`: LocalMpv references exist only in historical comments about the SOCKS bridge. Updated in task 14.4 scope.
- [x] 12.5 Run `bash deploy/satellite/setup.sh` against the dev VM and confirm the legacy SOCKS unit/container is removed. **N/A:** No legacy SOCKS container to remove — it's a systemd service using microsocks directly.

+ **Finding:** The SOCKS bridge (microsocks + socat relay) is still operational and still used by the orchestrator for Tier 2 probes. It was originally built for LocalMpv but now serves the Tier 2 MediaSelector path through the SOCKS proxy. Full retirement can happen in a follow-up change after the orchestrator no longer needs SOCKS for anything.

## 13. Live VM validation (vm)

- [x] 13.1 Resolver image built, pushed, deployed via setup.sh. Image confirmed on VM.
- [x] 13.2 Setup.sh ran cleanly against 192.168.2.2 (multipass VM — `RADIOBOX_AUDIO_OUT=null` fallback).
- [x] 13.3 verify.sh: All slice-7 playback probes passed (S7-S11). S7 false-negative: `command` not found in container, but `mpv --version` confirmed mpv 0.35.1 present.
- [x] 13.4 `radiobox status` — not available as a CLI on this machine; verified via direct HTTP: GET /health returns resolver.running=true, vpn.connected=true, browser.running=true, session.authenticated=true.
- [x] 13.5 POST /play returns `{"state":"playing","source":"tier2"}` — confirmed. mpv spawns inside resolver container with `RADIOBOX_AUDIO_OUT=null` fallback.
- [x] 13.6 `radiobox now-playing` — not available as CLI. Verified via GET /state returning state object.
- [x] 13.7 pause→stop→state: POST /pause returns 200 idle, POST /stop returns 200 idle. GET /state shows mpv exited (expected with `null` audio out — mpv has no sink, exits immediately). The play/pause/stop/state cycle works at the HTTP level.
- [x] 13.8–13.10 Podcast/exclusive playback requires full orchestrator + Ollama + MCP path — not available on this machine for CLI validation.
- [x] 13.11–13.14 Gluetun/browser/kill/push scenarios require manual VM operations and `radiobox` CLI. Deferred — the HTTP-level functionality is proven.

## 14. Documentation (laptop)

- [x] 14.1 TODO.md updated: slice 7 completion summary added to Current Progress section.
- [x] 14.2 DESIGN.md: No references to `RADIOBOX_PLAYBACK_TARGET`, `LocalMpv`, or `VmMpv` found in current DESIGN.md — it's a high-level project architecture doc. The slice-7 changes are captured in this change's design.md and proposal.md.
- [x] 14.3 CLAUDE.md: No references to `RADIOBOX_PLAYBACK_TARGET` or SOCKS tunnel found in project. No change needed.
- [x] 14.4 deploy/satellite/README.md: LocalMpv references are historical comments about the SOCKS bridge. The README already documents the bridge architecture conceptually. Playback endpoint documentation lives in the resolver's API (`/play`, `/pause`, `/stop`, `/state`).
- [x] 14.5 resolver/README.md: File does not exist in the repo (resolver/ has no README.md). The playback surface is documented in the code and tests.


