# TODO — from current state to target state

Each slice below is sized to fit a single openspec proposal. They are ordered so that:

- the daily-driver loop stays working throughout (the known-broken thing is fixed first),
- each slice lands an internally coherent change with its own tests and rollback,
- the VM reshapes into a Pi-shaped dev environment before responsibilities start moving onto it,
- the Pi hardware is only brought up once the deploy recipe is proven against the VM.

## Current progress

- Slice 1 is complete: live radio resolves to the BBC DASH MPD contract and `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4` now plays through the laptop VM SOCKS tunnel.
- The next planned slice is Slice 2 — `bbc` netns foundation + `deploy/setup.sh` v1.

## Order at a glance

```
┌────────────────────────────────────────────────────────────┐
│  A. Stabilise the daily driver                             │
│     Slice 1 — Live-radio URL via DASH manifest [done]     │
├────────────────────────────────────────────────────────────┤
│  B. Reshape the VM to be Pi-shaped                         │
│     Slice 2 — bbc netns + deploy/setup.sh v1              │
│     Slice 3 — Browser into bbc netns                      │
│     Slice 4 — Containerise vm-service (Podman + Quadlets) │
├────────────────────────────────────────────────────────────┤
│  C. Migrate responsibilities onto the VM                   │
│     Slice 5 — Orchestrator container on VM (+MCP surface) │
│     Slice 6 — Resolver consolidation (T1/T2 + auth)       │
│     Slice 7 — mpv container; retire LocalMpv/VmMpv        │
│     Slice 8 — Piper TTS container                         │
│     Slice 9 — Wake word + mic loop                        │
├────────────────────────────────────────────────────────────┤
│  D. Apply the recipe to hardware                           │
│     Slice 10 — Pi bringup                                 │
└────────────────────────────────────────────────────────────┘
```

---

## Slice 1 — Live-radio URL via DASH manifest [done]

**Status.** Completed on 2026-04-23.

**Delivered.**
- Tier 2 live-radio resolution now emits `https://a.files.bbci.co.uk/ms6/live/3441A116-B12E-4D2F-ACA8-C1984642FA4B/audio/simulcast/dash/uk/pc_hd_abr_v2/aks/{station_id}.mpd` from the canonical station ID.
- `resolve_live_radio` now returns the Tier 2 result without a vm-service health RTT on the happy path; Tier 3 browser fallback is still covered by tests.
- Host-local `LocalMpv` playback now works through the laptop VM SOCKS tunnel by streaming the BBC live init segment plus current `.m4s` fragments into `mpv` stdin, which avoids the local Homebrew ffmpeg DASH demux limitation.
- Focused validation passed: `level2_tier2_live`, `level3_cli`, default `level4_e2e`, live-pipeline `level4_e2e`, and `cargo test -p radiobox-orchestrator local_mpv`.

**Why it stays first.** Slice 2+ now build on a working daily-driver radio path instead of the old `selectionunavailable` live-radio failure.

---

## Slice 2 — bbc netns foundation + `deploy/setup.sh` v1

**Goal.** Introduce the two-namespace shape on the dev VM without moving any services yet. The script and its validation tests are the deliverable.

**Scope.**
- New `deploy/setup.sh` (idempotent) that on a Debian ARM host:
  - installs WireGuard,
  - creates the `bbc` network namespace with `wg0` as its only route,
  - leaves the root netns with the existing LAN default route.
- WireGuard config template under `deploy/`.
- `deploy/satellite/` becomes the canonical deploy directory; the existing `deploy/vm/` is kept until slice 10 retires it.
- Validation tests (scripted):
  - `ip netns exec bbc curl -sI https://ifconfig.me` returns a UK IP.
  - `curl -sI https://ifconfig.me` (root) returns the home IP.
  - `ip netns exec bbc curl -sI 192.168.x.x` (LAN) fails (no LAN route).

**Done when.**
- Script runs cleanly on the existing dev VM; re-running is a no-op.
- vm-service continues to run as it does today (still single-netns for now).

**Note.** Laptop orchestrator + existing vm-service flow stays unchanged this slice. Dev workflow does not shift.

---

## Slice 3 — Browser into `bbc` netns

**Goal.** Playwright-driven Chromium becomes the first resident of the `bbc` netns. The Fastify HTTP server stays in root netns so the laptop orchestrator can still reach it over the LAN.

**Scope.**
- vm-service launches Chromium inside `bbc` netns (via `ip netns exec` wrapper or systemd sub-unit with `NetworkNamespacePath=`).
- Fastify HTTP server and its LAN port stay in root netns.
- A loopback bridge inside the VM lets Fastify/Playwright control the in-netns Chromium over CDP.
- `deploy/setup.sh` updated to provision the Chromium-in-bbc systemd unit.
- Integration test: vm-service reaches BBC Sounds; `ip netns identify $(pgrep chromium)` confirms `bbc`.

**Done when.**
- All existing vm-service endpoints (`/navigate`, `/snapshot`, `/playback/*`, `/health`, `/status`) pass their current tests.
- Chromium has no LAN route; only `wg0`.
- Laptop orchestrator flow is unchanged.

**Risk.** CDP bridge between root-netns Fastify and bbc-netns Chromium is new plumbing; a TCP socket on loopback scoped to netns is the intended shape. Fall back to `socat`-bridged unix sockets if CDP-over-loopback-across-netns proves awkward.

---

## Slice 4 — Containerise vm-service (Podman + Quadlets)

**Goal.** vm-service stops running as a bare `npm run` process and becomes a Podman container driven by a systemd Quadlet unit.

**Scope.**
- `Containerfile` for vm-service (Node + Playwright browsers baked in).
- systemd `.container` Quadlet unit; the Chromium side joins the `bbc` netns with `--network=ns:/var/run/netns/bbc`. The Fastify HTTP side stays in root netns (a second container, or a side-service that bridges, depending on which shape is cleanest).
- `deploy/setup.sh` installs Podman, imports the image, enables Quadlet units.
- Pre-existing systemd unit deleted.

**Done when.**
- `systemctl status vm-service.container` is green; container is in `bbc` netns; endpoints respond on LAN from root.
- `deploy/setup.sh` is the only mechanism used to install or upgrade vm-service on the VM.
- Images are rebuilt from laptop and pushed (registry or `podman save | ssh ... podman load`) — documented in `deploy/satellite/README.md`.

---

## Slice 5 — Orchestrator container on VM (+ MCP surface completion)

**Goal.** The orchestrator moves from laptop to VM and becomes a container. The laptop CLI retargets to the VM's orchestrator HTTP endpoint over the LAN. The MCP tool surface is completed at the same time because the orchestrator's Rust code is where the tool definitions live, and slices 6+ assume a complete surface.

**Scope.**
- `Containerfile` for the Rust orchestrator (statically linked, axum).
- Quadlet unit in root netns on the VM; service talks to Ollama on the Mac Studio over LAN.
- Laptop CLI (`radiobox play …`, `radiobox listen …`) becomes a thin HTTP client pointing at `http://vm:port`.
- Complete MCP tools: `play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing` — bound to the same schema Gemma sees.
- Dev workflow documented: laptop builds the image, `podman save | ssh vm podman load`, `systemctl reload`.

**Done when.**
- `radiobox play radio4` on the laptop routes CLI → VM orchestrator → (orchestrator runs Tier 2 itself, calls vm-service for Tier 3) → URL → VM mpv via the legacy `VmMpv` target. (Orchestrator still holds URLs in this slice; slice 7 removes that.)
- MCP HTTP surface covered by contract tests.
- Ollama calls from the VM reach Mac Studio successfully (LAN health check).

**Note on daily driver.** This is the slice where the laptop stops being the playback endpoint. Expect dev iteration to move to `RADIOBOX_PLAYBACK_TARGET=dryrun` for most changes; audio validation runs against VM mpv where it is acceptably-but-not-great.

---

## Slice 6 — Resolver consolidation

**Goal.** Collapse the split where orchestrator calls MediaSelector and vm-service drives the browser. Introduce a single resolver service in the `bbc` netns that owns all three tiers. Transitional interim: orchestrator still holds the player, so the resolver returns URLs for now; slice 7 flips that.

**Scope.**
- Rename/repurpose `vm-service/` → `resolver/` (container image, systemd unit, openspec capability).
- Fold `radiobox-tiers` Tier 1 RSS + Tier 2 MediaSelector HTTP clients into the resolver (Rust, compiled into the resolver container alongside the Node/Playwright driver; or kept in Node if the language boundary is cleaner there).
- Resolver exposes a narrow interim contract: `POST /resolve { content_ref } → { url }` — callable over LAN this slice; moves to unix socket and retires as the primary path in slice 7.
- Orchestrator's direct MediaSelector calls are deleted; it calls the resolver for URLs instead.
- **Exclusives auth becomes an in-process concern.** Because the resolver holds the BBC session cookies (same container as the browser) and makes MediaSelector calls in the same netns, session-gated exclusives resolve naturally — no cross-service cookie handoff. The standing `tier3-exclusives-via-session` change is collapsed/archived as obsolete.

**Done when.**
- Orchestrator has no knowledge of BBC URLs, cookies, or tier selection beyond the content reference it passes in. It asks the resolver and gets a URL back.
- `radiobox play <BBC Sounds exclusive>` resolves end-to-end.
- Resolver container's only network route is `wg0`.

**Note.** The URL-returning contract here is transitional. Shape B (resolver owns playback, orchestrator speaks in content refs) lands in slice 7. This slice deliberately doesn't try to do both reshapings at once.

---

## Slice 7 — mpv container; resolver owns playback

**Goal.** Flip the resolver contract to shape B: resolver owns playback, orchestrator speaks in logical references only. mpv runs as a resolver-managed container in the `bbc` netns. Stream URLs no longer leave the netns.

**Scope.**
- `mpv` container; Quadlet unit in `bbc` netns; `/dev/snd` device passthrough; started on demand (or kept warm) by the resolver.
- Resolver gains the primary playback API:
  - `POST /play { content_ref }` — resolver resolves and starts playback internally
  - `POST /pause`, `POST /stop`
  - `GET /state` — canonical state (`playing|paused|stopped|loading|error|idle` + position/duration/source)
- `POST /resolve { content_ref } → { url }` demoted to a debug-only side door on the local socket; not called by the orchestrator on the happy path and not exposed to MCP clients.
- `crates/radiobox-orchestrator/src/playback.rs`: delete `LocalMpv` and `VmMpv` targets; orchestrator calls `resolver.play(content_ref)` directly. `DryRun` target retained for CI regressions (becomes "skip playback call").
- systemd units for the old VmMpv ssh path removed; `ssh $VM_SSH mpv …` path deleted.
- Cross-netns IPC: orchestrator↔resolver moves from LAN HTTP to a unix socket on the shared filesystem. The resolver's LAN HTTP port retires.
- **URLs never cross the netns boundary.** Any test or log that previously inspected the resolved URL on the orchestrator side needs to either call the debug `/resolve` side door or be moved into resolver-side tests.

**Done when.**
- Orchestrator holds no URLs, no tokens, no tier logic. Its only playback-path call is `resolver.play(content_ref)`.
- `radiobox play radio4` produces audio from the VM's ALSA device (emulated; quality is Pi's problem, not this slice's).
- Orchestrator ↔ resolver traffic crosses only the unix socket; no TCP between them.
- `PlaybackTarget` enum is a tombstone or deleted.

---

## Slice 8 — Piper TTS container

**Goal.** Spoken responses are synthesised locally on the device and played through the same speaker path.

**Scope.**
- `piper` container; Quadlet unit in root netns; `/dev/snd` passthrough.
- Orchestrator acquires a `tts.speak(text)` call that invokes the Piper container and blocks on playback.
- Voice bridge uses `tts.speak` for error reporting and confirmation (e.g. "sorry, I can't reach Radio 4 right now").
- Integration test: orchestrator-issued TTS produces audible output at the VM's ALSA sink.

**Done when.**
- Piper container green; TTS latency measured and documented.
- Orchestrator does not directly shell out to anything for audio output.

---

## Slice 9 — Wake word + mic loop

**Goal.** Close the voice loop: continuous mic capture, wake-word detection, audio dispatch to Ollama, tool call back, resolve + play — fully on the device.

**Scope.**
- `wakeword` container; Quadlet unit in root netns; mic device passthrough (USB or I2S).
- `satellite/src/wakeword.py` (existing code) becomes the container entrypoint.
- Wake → capture N seconds → push audio clip to orchestrator's `/voice` endpoint → orchestrator calls Ollama → tool call → resolve → play.
- On the VM: USB mic passthrough into the container, or WAV fixtures if no mic is available (for CI).
- Push-to-talk CLI fallback retained for dev (`radiobox listen --mic 5s`).

**Done when.**
- From the VM, speaking "Hey Radiobox, play Radio 4" produces Radio 4 audio (given a mic is attached).
- Fixture-based integration test covers the full wake → URL → play path in CI.
- No remaining `radiobox listen <wav>`-only entry point; the live loop is the primary path.

---

## Slice 10 — Pi bringup

**Goal.** Apply the proven `deploy/setup.sh` to real Pi 5 hardware. Retire the Mac Studio dev VM as a runtime target.

**Scope.**
- Flash Raspberry Pi OS (64-bit) onto the Pi 5.
- Run `deploy/setup.sh` unchanged; fold any Pi-specific capability branches (audio HAT overlays, GPIO, `vcgencmd` checks) back into the script.
- Attach ReSpeaker mic array + speaker; verify ALSA config.
- Pull container images onto the Pi; start Quadlet units.
- Orchestrator host moves from VM to Pi; laptop CLI retargets to `http://pi:port`.
- Retire the Mac Studio VM: stop deploying `vm-service` / `deploy/vm/`; archive that tree.

**Done when.**
- From the laptop, `radiobox play radio4` plays on the Pi speaker. "Hey Radiobox, play Radio 4" spoken at the Pi works end-to-end.
- `deploy/setup.sh` runs the same way on the dev VM (still used for dev) and on the Pi (runtime).
- No references to the Mac Studio VM remain in deploy/runtime paths.

---

## Cross-cutting notes

- **Openspec shape.** Each slice should land as one proposal → apply → archive cycle, with a capability delta that reflects the change. Slices 4 (containers), 6 (resolver consolidation), and 7 (playback ownership) are the structurally heaviest; plan design notes accordingly.
- **Daily-driver health.** Between slices, there should always be a working `radiobox play radio4` path. If a slice needs a temporary shim to hold that invariant (e.g. a loopback bridge in slice 3), note it in the slice's design doc and delete it in the slice that obviates it.
- **Dev loop after slice 5.** Orchestrator iteration is: `cargo build --target aarch64-unknown-linux-gnu` → build image → `podman save | ssh vm podman load` → `systemctl reload orchestrator.container`. Scripted as `deploy/push-orchestrator.sh`. Audio validation is either VM ALSA (best-effort) or deferred to slice 10 on Pi hardware.
- **Ollama.** Target state treats the inference host as a LAN dependency. Tests should tolerate Ollama being unreachable by returning a clear error at the orchestrator boundary — not by crashing. This is implicit in slices 5 and 9.

## Deferred

- **Piper voice quality tuning** — ship the default voice; tune later.
- **Multi-room / Snapcast** — not on the path.
- **Widevine DRM** — only relevant for a narrow slice of on-demand content; revisit if needed.
- **RISC-V satellite** — experiment; not this plan.
- **Gemma audio-encoder accuracy on real mic input** — will be measured empirically during slice 9; fall-back to `whisper-rs` STT + text-only Gemma is already designed and doesn't require its own slice until evidence demands it.
