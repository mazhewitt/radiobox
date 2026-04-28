## Why

After slice 6, the resolver owns all three content tiers and the BBC ID session cookies, but the orchestrator still owns the player. To play a tier-3 exclusive, the resolver has to hand a stream URL and (effectively) cookie-bearing context across the orchestrator/resolver boundary just so a different process can pass them to mpv. Collapsing playback into the resolver eliminates that leak, retires the slice-2 SSH/SOCKS shim, and finishes the "orchestrator speaks in references, resolver speaks in audio" reshape that Phase C of `TODO.md` has been building toward.

This is slice 7 of the Phase 3 (on-VM containers) plan in `TODO.md`. It involves Tier 1, Tier 2, and Tier 3 unchanged in behaviour — only the *consumer* of the resolved URL moves, from a Rust playback target to an in-process mpv child of the resolver. Deployment target stays the dev VM (Mac Studio multipass guest); Pi bringup remains slice 10.

## What Changes

- **Pre-flight spike — done (2026-04-28).** Outcome (a): the canonical Lima qemu dev VM (`radiobox-lima-spike-qemu`, `audio.device: coreaudio`) exposes a real `snd_hda_intel` ALSA card; `mpv --ao=alsa` plays audibly through the host's CoreAudio sink. The dev path uses real ALSA: `RADIOBOX_AUDIO_OUT=alsa` is the default for the dev VM, with `null` retained as the documented fallback for guests without ALSA (vz Lima, legacy SSH target, CI). Provisioning gap caught and fixed: `deploy/vm/setup.sh` now adds the guest login user to the `audio` group unconditionally on the qemu branch (without it, `/dev/snd/*`'s `root:audio crw-rw----` perms block userspace ALSA even though the kernel sees the card).
- Resolver gains a playback API:
  - `POST /play { kind, name }` — resolves internally, spawns mpv, returns once mpv reports playback start.
  - `POST /pause`, `POST /stop` — sent to the running mpv via mpv's JSON IPC (`--input-ipc-server=/tmp/mpv-ipc.sock`).
  - `GET /state` — `{ state: "playing"|"paused"|"stopped"|"loading"|"error"|"idle", title?, position_s?, duration_s?, source?: "tier1"|"tier2"|"tier3" }`. Position/duration nullable (live radio has no duration).
- mpv runs as a child process of the resolver (Node `child_process.spawn`), not a separate Quadlet. Single `/dev/snd` passthrough, single lifecycle. The resolver Quadlet gains `AddDevice=/dev/snd` (and the mpv binary is added to the resolver image).
- **BREAKING (capability-visible):** `POST /resolve` is demoted to a debug-only side door. The orchestrator no longer calls it on the happy path; MCP clients never see it. Resolver-side tests still call it directly. Documented as "may return URLs to the local loopback for debugging; not a stable contract."
- **BREAKING (operator-visible):** `RADIOBOX_PLAYBACK_TARGET=local|vm` is removed. The orchestrator has one playback path: delegate to resolver `/play`. `RADIOBOX_DRY_RUN=true` replaces `RADIOBOX_PLAYBACK_TARGET=dryrun` for CI tests that want to skip the resolver `/play` call.
- `crates/radiobox-orchestrator/src/playback.rs`: `PlaybackTarget` enum deleted. `crates/radiobox-orchestrator/src/playback/local_mpv.rs` (DASH manifest parsing, segment polling, SOCKS-tunnelled mpv stdin) and `vm_mpv.rs` (the `ssh $VM_SSH mpv …` shell-out) deleted entirely.
- The orchestrator's MCP `play_*` handlers call the resolver's `/play` and forward the resolver's response envelope. The MCP envelope shape from slice 5 is unchanged from the caller's perspective — the orchestrator simply doesn't carry a URL through it anymore.
- `now_playing` MCP tool: orchestrator forwards a `GET /state` to the resolver and maps the body into the existing MCP envelope. `playback_control` MCP tool: orchestrator forwards `pause`/`stop` to the resolver's `/pause`/`/stop`.
- **Slice-2 SOCKS shim retired.** The bbc-side SOCKS proxy (Quadlet + container) and the laptop's `ssh -L`-based LocalMpv tunnel script are deleted. There is no laptop-side playback path anymore — playback happens where the orchestrator is.
- **Exclusives stay working.** When the resolver invokes mpv for a tier-3 HLS URL, it queries the Playwright context's cookie jar (same code path slice 6 uses for MediaSelector) and passes the cookies via mpv's `--http-header-fields=Cookie: <jar>`. No new cookie management surface.
- **Transport stays as-is.** Orchestrator↔resolver continues to use `127.0.0.1:3000` via the existing Gluetun port-publish. Both endpoints sit on the VM's root loopback (never LAN). The "URLs never cross the netns boundary" goal is achieved by demoting `/resolve` from the happy path, not by switching to a unix socket. No shared-Volume plumbing this slice.
- `deploy/satellite/verify.sh`: new probes asserting `/dev/snd` is mounted into the resolver, mpv binary is present in the image, `POST /play { kind: "live_radio", name: "radio4" }` returns 200 with `state: "playing"`, and `GET /state` reflects that state. Probes for the deleted SOCKS shim removed.

## Capabilities

### New Capabilities
None — the resolver-internal capability `content-resolution-service` already exists from slice 6 and is the natural home for the new endpoints. No fresh capability boundary justifies splitting playback into its own.

### Modified Capabilities
- `content-resolution-service`: ADD `/play`, `/pause`, `/stop`, `/state` endpoint requirements; MODIFY `/resolve` requirement to mark it as a debug side door (no stability guarantees, not in the orchestrator happy path).
- `playback`: REMOVE the orchestrator-side `LocalMpv`/`VmMpv`/target-selection requirements. ADD a single requirement that the orchestrator delegates all playback to the resolver via `/play`/`/pause`/`/stop`/`/state`. The slice-2 SOCKS shim requirements are removed.
- `resolver-packaging`: ADD `AddDevice=/dev/snd` to the resolver Quadlet; ADD mpv binary to the resolver runtime image; ADD a `RADIOBOX_AUDIO_OUT` env knob (`alsa|null`) wired through to mpv's `--ao` flag.
- `mcp-tool-surface`: MODIFY `play_*`/`now_playing`/`playback_control` to remove URL fields from the response envelope; the orchestrator forwards the resolver's state and never returns a `stream_url`.
- `network-isolation`: MODIFY to retire the slice-2 SOCKS-shim requirement (the bbc-side SOCKS proxy is removed; no laptop-side playback path exists). Audio-stream egress (mpv's HLS/DASH segment fetches) follows the same Gluetun path as MediaSelector and the browser, which the existing requirements already cover.

## Impact

- **Code:**
  - `resolver/src/playback.ts` (already exists from slice 6 era — extend or replace with the new mpv-child-process implementation): `startPlayback(contentRef)`, `pausePlayback()`, `stopPlayback()`, `getState()`. Spawns/manages mpv via `child_process.spawn`, communicates via JSON IPC on a per-instance unix socket.
  - `resolver/src/playRoute.ts` (new): registers `POST /play`, `POST /pause`, `POST /stop`, `GET /state`. Validates body shape; maps internal errors to the resolver's existing `ResolverError` envelope.
  - `resolver/src/tiers/cookieJar.ts` (or inline in `playback.ts`): query the Playwright context for BBC cookies, format as a `Cookie:` header value for mpv. Same code path slice 6 uses for MediaSelector.
  - `resolver/Containerfile`: install `mpv` (`apt-get install -y mpv`), confirm the binary is on PATH, document expected size delta.
  - `crates/radiobox-orchestrator/src/playback.rs`: file deleted. `PlaybackTarget` enum removed. `RADIOBOX_PLAYBACK_TARGET` env var removed.
  - `crates/radiobox-orchestrator/src/playback/local_mpv.rs`, `vm_mpv.rs`, `dry_run.rs`: deleted. (`DryRun` migrates to `RADIOBOX_DRY_RUN=true` consulted at the resolver-client call site.)
  - `crates/radiobox-orchestrator/src/resolve.rs`: gains `play()`, `pause()`, `stop()`, `state()` methods alongside the existing `resolve()` method (which becomes test-only / debug-only on the orchestrator side too).
  - `crates/radiobox-orchestrator/src/http.rs`: MCP `play_*`/`now_playing`/`playback_control` handlers updated to call the new resolver methods. Response envelope no longer carries `stream_url`.
- **Provisioning:**
  - `deploy/satellite/quadlets/radiobox-resolver.container`: `AddDevice=/dev/snd` added; new `Environment=RADIOBOX_AUDIO_OUT=...` (default per spike outcome).
  - `deploy/satellite/quadlets/<bbc-side-socks-shim>.container` (if it exists as its own unit): deleted from the repo. Provisioner removes the unit and image from the guest.
  - `deploy/<laptop-side-ssh-tunnel-script>` (the LocalMpv `ssh -L` wrapper): deleted from the repo.
  - `deploy/satellite/provision-guest.sh`: install steps for the new `AddDevice` line; legacy SOCKS-shim removal steps; `RADIOBOX_AUDIO_OUT` written into `/etc/radiobox/resolver.env` based on the spike outcome.
  - `deploy/satellite/verify.sh`: new probes for `/dev/snd` mount, mpv binary, `/play` smoke, `/state` shape; old probes for the SOCKS shim removed.
- **Dependencies:**
  - Resolver image gains `mpv` (Debian package). No new Node deps — existing `child_process` and the Playwright cookie API cover the work.
  - Orchestrator drops crates that were only used by the deleted DASH-parsing path in `local_mpv.rs` (XML parsers, segment-fetch HTTP utilities). `cargo build --release` should report a smaller dep tree.
- **Daily driver:** `radiobox play radio4`, `radiobox play <podcast>`, `radiobox play "Desert Island Discs"`, and `radiobox play <BBC Sounds exclusive>` all keep working end-to-end. Stream URLs no longer appear in any orchestrator-side log or MCP response. `radiobox status` continues to work via the unchanged orchestrator `/health` endpoint.
- **Slice 8 (Piper TTS):** inherits a resolver that already owns `/dev/snd` and ALSA arbitration. Piper either becomes a second resolver capability (preferred — same audio sink, no contention) or a separate container with its own audio passthrough (revisit at slice 8 design).
- **Slice 10 (Pi):** inherits a resolver that runs mpv against `/dev/snd`. The Pi's audio HAT replaces the dev VM's `--ao=null` with real ALSA via the same env knob — no slice-7 code change needed, just a different `RADIOBOX_AUDIO_OUT` value at provision time.
- **Operator workflow:** `deploy/push-resolver.sh` is unchanged (it already rebuilds + pushes + restarts). The `RADIOBOX_PLAYBACK_TARGET` env var disappears from the laptop CLI; documented as a removed knob.
