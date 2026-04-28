## Context

After slice 6, the system shape is:

```
laptop (CLI) ──HTTP──▶ orchestrator container (root netns, host network) ──HTTP 127.0.0.1:3000──▶ resolver container (bbc netns via Gluetun)
                          │                                                         │
                          ├── PlaybackTarget::LocalMpv (laptop mpv via SSH/SOCKS)    └── Playwright + Tier 1/2/3 + cookie jar
                          ├── PlaybackTarget::VmMpv  (ssh $VM_SSH mpv …)
                          └── PlaybackTarget::DryRun (CI no-op)
```

The resolver returns a `stream_url` over HTTP; the orchestrator hands that URL (and, for tier-3 exclusives, effectively the cookie context too) to one of three playback targets. The targets all live in `crates/radiobox-orchestrator/src/playback/`.

The slice-2 SOCKS shim is the part of this that's most clearly debt: it exists only so the laptop's `LocalMpv` target can fetch BBC HLS/DASH segments through a UK exit. With orchestrator on the VM (slice 5) and the resolver owning all tiers (slice 6), there's no caller left for the laptop-side LocalMpv path. The shim outlives its callers.

The dev VM is a Lima Debian ARM guest on a MacBook. Whether it has a usable `/dev/snd` was the open question driving the spike. Resolved 2026-04-28: the Lima qemu profile with `audio.device: coreaudio` exposes a real `snd_hda_intel` ALSA card to the guest; `mpv --ao=alsa` plays audibly through the host's CoreAudio sink. One provisioning gap surfaced (the guest login user must be in the `audio` group or `/dev/snd/*`'s `root:audio crw-rw----` perms block userspace ALSA) and is now folded into `deploy/vm/setup.sh`.


## Goals / Non-Goals

**Goals:**
- Eliminate orchestrator-side knowledge of stream URLs and tier semantics. After this slice, the only thing the orchestrator carries is `{ kind, name }` in and `{ state, title, ... }` out.
- Single audio sink, single lifecycle: mpv as a child of the resolver process, not a separate Quadlet.
- Retire the slice-2 SOCKS shim without breaking the daily driver.
- Keep tier-3 exclusives playable end-to-end (cookie jar already lives where mpv will be spawned).
- Deterministic dev-VM smoke regardless of audio-hardware availability — the spike outcome decides the dev-side `--ao` flag, but the slice ships either way.

**Non-Goals:**
- Volume control, seek, queue, prev/next, playlists. Out of scope; revisit if user-facing voice flows demand them.
- Mid-stream BBC ID session refresh. The resolver hands the current cookie jar to mpv at spawn time. If a session expires mid-playback, playback ends and the user retries. Documented as a known limitation.
- Switching the orchestrator↔resolver transport to a unix socket. Both ends are root-loopback on the VM. No leakage to fix; not worth the shared-Volume plumbing.
- Splitting playback into its own openspec capability. The natural home is `content-resolution-service` (already the resolver's HTTP capability from slice 6).
- Refactoring the slice-5 MCP envelope. The orchestrator forwards the resolver's response into the existing envelope; field-level changes only (drop `stream_url`).

## Decisions

### D1. mpv as a child process of the resolver, not its own Quadlet

**Decision.** Add `mpv` to the resolver image (`apt-get install -y mpv`). The resolver spawns mpv via Node `child_process.spawn` when `/play` is called and manages it via mpv's JSON IPC over a per-instance unix socket (`--input-ipc-server=/tmp/mpv-ipc.sock`).

**Why.** The two relevant sinks (audio output and the BBC cookie jar) both live inside the resolver process. A separate `mpv.container` would mean: another Quadlet to provision, another `/dev/snd` passthrough to manage, an additional IPC channel between the resolver and a sibling container, and a multi-container-failure shape (resolver up, mpv down — what's the user-visible state?). One process is simpler in every dimension that matters for slice 7. Splitting later is cheap; an mpv Quadlet would add up to ~50 lines of `.container` config and ~one extra Volume share for the IPC socket — not load-bearing work to defer.

**Alternatives considered.**
- *Separate mpv container.* Cleaner failure isolation in theory, but adds plumbing (`/dev/snd` on a second container, IPC socket via shared Volume, Quadlet ordering) for no concrete benefit. Rejected.
- *Spawn mpv per-track and let it exit on stream end.* Simpler than long-lived mpv but loses pause/state semantics. Rejected — `/state` and `/pause` are explicit slice-7 requirements.
- *Use `libmpv` (the embeddable library) via a Node binding.* No mature Node binding exists; child-process IPC is the canonical mpv-control approach. Rejected as accidental complexity.

### D2. mpv lifecycle: one long-lived instance per playback session

**Decision.** When `/play` is called and an mpv instance already exists, the resolver kills it (SIGTERM with a 2s grace, then SIGKILL) before spawning a new one. There is at most one mpv child at any time. The resolver tracks the child PID and the IPC socket path on its own state.

**Why.** Multiple concurrent mpvs would compete for `/dev/snd` (or `--ao=null` does nothing useful concurrently). The user model is "one thing playing at a time." A pool of pre-warmed mpvs is a YAGNI optimisation; cold-start mpv latency is sub-second.

**Alternatives considered.**
- *Pool of warm mpvs, route the next play to the next instance.* Saves cold-start latency. Rejected — measure first, optimise later. The single-mpv model also matches what the user-facing voice loop wants ("stop the current thing, start the new thing").

### D3. mpv state model: derive from JSON IPC, not poll-and-parse

**Decision.** The resolver subscribes to mpv's `pause`, `idle-active`, `playback-time`, `duration`, `eof-reached`, and `media-title` properties via the `observe_property` IPC command. Internal state machine reflects those events: `loading` (mpv spawned, not yet playing), `playing` (idle-active=false, pause=false), `paused`, `stopped` (mpv exited cleanly), `error` (mpv exited non-zero or property `playback-time` stalled past a timeout), `idle` (no mpv child).

**Why.** Property observers are mpv's canonical "tell me when state changes" channel. Polling `pause` and `playback-time` from a JS interval would be racy with stream end events.

**Alternatives considered.**
- *Parse mpv stdout/stderr.* Brittle; mpv's log format isn't a stable API. Rejected.
- *Use mpv's HTTP/D-Bus interface.* Both exist but require extra setup and aren't a clean fit for "child process inside a container." Rejected.

### D4. Tier-3 exclusives auth: cookie-jar → `--http-header-fields=Cookie`

**Decision.** Before spawning mpv for a tier-3 HLS URL, the resolver queries the Playwright context's cookie jar (`context.cookies('https://www.bbc.co.uk')` — same call used by `getCookieHeader()` in `resolver/src/resolveRoute.ts`), formats them as a single `Cookie:` header value, and passes it to mpv via `--http-header-fields=Cookie: <value>`.

**Why.** mpv applies `--http-header-fields` to all HTTP requests it makes for the stream — including HLS playlist refreshes and segment fetches. The header travels through mpv's libcurl HTTP path, so this is the same auth surface the slice-3/4/6 MediaSelector calls already exercise. No new cookie-management code; the jar lookup is one line.

**Alternatives considered.**
- *Have the resolver download HLS to disk and feed mpv a local file.* Sidesteps mpv's HTTP entirely. Rejected — adds disk I/O, breaks live (radio) streams, doesn't solve the segment-refresh problem.
- *Run a local HTTP-rewriting proxy that injects cookies.* Significant new component. Rejected as overkill for what is fundamentally a header-set problem.

### D5. `RADIOBOX_AUDIO_OUT` env knob, set by spike outcome

**Decision.** The resolver reads `RADIOBOX_AUDIO_OUT` (default `alsa`) and passes its value to mpv as `--ao=<value>`. Valid values for slice 7: `alsa`, `null`. The provisioner writes the spike-determined value into `/etc/radiobox/resolver.env` per environment. On Pi (slice 10), this becomes `alsa`; on the dev VM, it becomes whatever the spike says.

**Why.** Decouples the audio-output decision from the code. The same image runs on dev VM and Pi with no rebuild — only the env file differs. Adds one knob, removes one branching point in the code (`#ifdef DEV` antipatterns).

**Alternatives considered.**
- *Hard-code `--ao=null` for dev and `--ao=alsa` for Pi via build-time flags.* Rejected — same image should run in both environments.
- *Detect at startup whether `/dev/snd` exists and pick `--ao` accordingly.* Plausible, but auto-detection hides operator intent. Explicit env is more debuggable.

### D6. Transport: keep `127.0.0.1:3000` HTTP, do not migrate to unix socket

**Decision.** The orchestrator continues to call the resolver at `127.0.0.1:3000` via Gluetun's existing port-publish. The new `/play`/`/pause`/`/stop`/`/state` endpoints live on the same Fastify instance as `/resolve` and `/health`.

**Why.** The earlier slice-7 draft proposed migrating to a unix socket on a shared Volume. After slice 6 both endpoints are on the VM's root loopback (Gluetun publishes `127.0.0.1:3000:3000`, never to LAN). The "URLs never cross the netns boundary" goal is achieved by demoting `/resolve` from the orchestrator's happy path; the transport switch buys nothing concrete and adds: a shared-filesystem mount between two Quadlets, a different IPC test surface, and one more thing to debug. Skip.

**Alternatives considered.**
- *Unix socket on shared Volume.* Rejected for the reasons above.
- *gRPC instead of REST.* Rejected — Fastify + reqwest already work and the surface is small enough that a binary protocol's ergonomic gains are marginal.

### D7. `DryRun` migrates from a target enum to an env flag at the orchestrator's resolver-client call site

**Decision.** Delete `crates/radiobox-orchestrator/src/playback/dry_run.rs`. Read `RADIOBOX_DRY_RUN=true` in the orchestrator's resolver-client wrapper (the new `play()`/`pause()`/`stop()` methods on the resolver client). When set, return a synthetic `{ state: "playing", title: "<dry-run>" }` envelope without making the HTTP call.

**Why.** `DryRun` was always a CI shortcut; modeling it as a "playback target" gave it the same status as `LocalMpv` and `VmMpv`. With those gone, an env flag is the right shape — the question is "should the orchestrator skip its outbound call?", not "what kind of player am I?".

**Alternatives considered.**
- *Resolver-side dry-run mode.* Pushes the CI concern across a service boundary. Rejected.
- *Keep a `PlaybackTarget` enum with one variant.* Tombstone debt. Rejected.

### D8. mpv liveness, stuck-stream, and zombie-child handling

**Decision.** The resolver tracks two timeouts:
- *Spawn-to-playing.* If mpv hasn't reported `idle-active=false` within 15s of spawn, kill it and return `error` with kind `playback_failed_to_start`.
- *Stalled stream.* If `playback-time` doesn't advance for 30s while in state `playing`, kill mpv and transition to `error` with kind `playback_stalled`.

The resolver also installs a `SIGCHLD` handler so unexpected mpv exits transition state to `error` with kind `playback_exited` (carrying mpv's exit code in the message).

**Why.** Without these, mpv hanging on a bad stream would leave the resolver claiming `playing` forever, with no recovery short of restarting the container. The timeout values (15s start, 30s stall) are conservative — bad streams can be flaky for short periods, but a half-minute of no progress is unambiguously stuck.

**Alternatives considered.**
- *Container-level `Restart=on-failure` only.* Doesn't help — the resolver process is fine; only the mpv child is wedged.
- *Tighter timeouts (5s/10s).* Risky — BBC live radio's startup latency is occasionally several seconds. Stick with the conservative values; tune if real usage demands.

## Risks / Trade-offs

- **Risk:** `/dev/snd` doesn't exist on the dev VM, the spike fails, and we have to ship `--ao=null` for dev. **Mitigation:** That's the recommended fallback path — the slice's design already assumes this is plausible. The dev-VM smoke probe asserts "mpv started, mpv reported `playing`, mpv consumed the manifest" without requiring an actual sink. Real-audio QA defers to slice 10 on Pi.
- **Risk:** mpv child leaks if the resolver container OOMs or panics. **Mitigation:** Podman cleans up child processes on container exit. The Containerfile sets the resolver process as PID 1 (or runs under `tini`) so signals propagate to mpv. Tested by killing the resolver container and asserting no orphan mpv processes remain on the host.
- **Risk:** mpv's `--http-header-fields` doesn't apply the cookie to HLS segment refreshes the way it does to the initial playlist fetch. **Mitigation:** Verified in the spike (or first integration test) — if true, we fall back to mpv's `--ytdl=no` + manual segment fetch via the resolver. Not expected to be needed; mpv's libcurl integration applies headers uniformly.
- **Risk:** Removing the slice-2 SOCKS shim breaks something we haven't traced. **Mitigation:** `git grep` for `LocalMpv`, `RADIOBOX_PLAYBACK_TARGET`, `ssh -L`, the SOCKS-proxy container name. Verify all references are dead before removing the unit. Daily-driver smoke (`radiobox play radio4`) covers the happy path post-removal.
- **Risk:** Tier-3 cookie expiry mid-playback causes a hard fail. **Mitigation:** Documented limitation; user retries. A future slice can add cookie-refresh-on-401 if usage shows it matters.
- **Trade-off:** Single-mpv-instance model means "switch from radio4 to radio6" requires a kill+respawn (~1 second of silence). Acceptable; matches the user mental model. A pool would hide this latency at the cost of complexity. Defer.
- **Trade-off:** The orchestrator's `now_playing` MCP response no longer carries `stream_url`. Any test or third-party tool that grepped for the URL has to either call the resolver's debug `/resolve` directly or be rewritten to consume `state`. The slice-5 contract test (`mcp_contract.rs`) is the one currently-known caller; updating it is part of the implementation tasks.

## Migration Plan

1. **Spike** the dev-VM `/dev/snd` question. Write the outcome into `design.md` as a follow-up note (D5 default value), and into `/etc/radiobox/resolver.env` on the dev VM via `provision-guest.sh`.
2. **Add the new endpoints alongside the old `/resolve`.** Resolver supports `/play`/`/pause`/`/stop`/`/state` *and* `/resolve` simultaneously. Daily driver still works through `/resolve`.
3. **Update the orchestrator** to call `/play`/etc. on the happy path. `RADIOBOX_PLAYBACK_TARGET=local|vm` paths are still wired but no longer the default — the orchestrator's MCP `play_*` handlers route through the new resolver client. CI still validates the old paths until step 5.
4. **Live-validate on the dev VM.** Smoke `radiobox play radio4`/podcast/on-demand/exclusive end-to-end via the new path. Confirm `/state` reports the right thing through pause/stop transitions.
5. **Delete the old paths.** Remove `playback/{local_mpv,vm_mpv,dry_run}.rs`, the `PlaybackTarget` enum, the slice-2 SOCKS shim Quadlet (and its repo source), and the laptop-side `ssh -L` wrapper. Convert `DryRun` to `RADIOBOX_DRY_RUN=true`.
6. **Demote `/resolve`** in the spec — keep the endpoint, mark it debug-only. Update orchestrator-side tests that asserted URL presence to either call `/resolve` directly or be moved into resolver-side tests.
7. **Ship.** Single `deploy/satellite/setup.sh` run + `deploy/push-resolver.sh` for the new image + `deploy/push-orchestrator.sh` for the slimmed-down orchestrator.

**Rollback strategy.** Steps 2–4 are non-breaking — the old paths still exist. If something goes wrong in live validation, revert the MCP-handler change in the orchestrator (one PR, one file). Step 5 (the deletion) is the irreversible part; only land it once steps 2–4 are green for at least one full daily-driver session.

## Open Questions

- **Q1 (spike).** Does `/dev/snd` work on the dev VM? Decides the default `RADIOBOX_AUDIO_OUT` value. **Resolved: 2026-04-28 (re-tested on the correct VM).** The first run of the spike hit the legacy SSH target (`192.168.2.2`) which has no audio passthrough and concluded `null`. Re-running on the actual canonical dev VM — `radiobox-lima-spike-qemu`, the Lima qemu guest with `audio.device: coreaudio` — gives outcome (a): `/proc/asound/cards` shows `0 [Intel]: HDA-Intel`, `mpv --ao=alsa /usr/share/sounds/alsa/Front_Center.wav` plays audibly through the host's CoreAudio sink, exit code 0. One missing provisioning step surfaced and was fixed: `/dev/snd/*` is `root:audio crw-rw----`, so the guest login user must be in the `audio` group; `deploy/vm/setup.sh` now runs `usermod -aG audio` unconditionally on the qemu branch. **Decision: `RADIOBOX_AUDIO_OUT=alsa` is the default for the qemu dev VM** (and Pi at slice 10). `null` is retained as the documented fallback for guests without ALSA hardware (vz Lima profile, the legacy SSH target, CI). The provisioner writes the per-environment value into `/etc/radiobox/resolver.env`.
- **Q2.** Should the resolver refuse to start if `RADIOBOX_AUDIO_OUT=alsa` and `/dev/snd` is absent (fail-fast), or fall back to `null` with a warning? Lean fail-fast — surprises in audio output are operationally bad.
- **Q3.** mpv binary version. Debian bookworm-slim ships mpv 0.35; Pi OS ships 0.35 too. No incompatibility expected. Document the assumption in the Containerfile comment block.
- **Q4.** Does the orchestrator's `now_playing` MCP envelope need a new field for `state`, or does the existing `tier`/`title`/`status` shape cover it? Likely just renames. Resolved during the orchestrator-side rewrite (task 11.x).
