# TODO — from current state to target state

Each slice below is sized to fit a single openspec proposal. They are ordered so that:

- the daily-driver loop stays working throughout (the known-broken thing is fixed first),
- each slice lands an internally coherent change with its own tests and rollback,
- the VM reshapes into a Pi-shaped dev environment before responsibilities start moving onto it,
- the Pi hardware is only brought up once the deploy recipe is proven against the VM.

## Current progress

- Slice 1 is complete: live radio resolves to the BBC DASH MPD contract and `RADIOBOX_PLAYBACK_TARGET=local radiobox play radio4` now plays through the laptop VM SOCKS tunnel.
- Slice 2 is complete: the Gluetun-backed `bbc` namespace, verify probes, and laptop-side SOCKS bridge are now the daily-driver base.
- Slice 3 is complete: Chromium runs in Podman inside `bbc`, resolver connects over CDP from root on `127.0.0.1:9222`, the broken on-demand BBC Sounds regression is closed, and `deploy/vm/deploy.sh` redeploys the Fastify-only unit cleanly.
- Slice 4 is complete: resolver is now a Quadlet-managed container alongside Gluetun and Chromium; in-process CDP recovery replaces forced-exit/systemd-restart; live validations 4.7 (idempotency), 8.7 (Gluetun cascade), and 8.8 (storage-state persistence) are confirmed.
- Slice 5 is complete: orchestrator runs as a container on the VM; MCP HTTP surface is complete; dev-loop via `deploy/push-orchestrator.sh` is proven.
- Slice 6 is complete: Tier 1 (RSS) and Tier 2 (MediaSelector) logic is ported from Rust to the Node.js resolver; the orchestrator exclusively uses the `/resolve` HTTP endpoint; the resolver runs entirely inside the `bbc` netns (Gluetun-shared) with no LAN route; BBC Sounds exclusives resolve in-process via the shared cookie jar.
- Slice 7 is complete: mpv runs as a resolver child process with `/dev/snd` passthrough; orchestrator holds no URLs or tier logic (`PlaybackTarget` enum deleted, `RADIOBOX_PLAYBACK_TARGET` removed); resolver gains playback API (`POST /play`, `POST /pause`, `POST /stop`, `GET /state`); slice-2 SOCKS shim retired (bbc-side microsocks proxy and laptop-side `ssh -L` tunnel deleted); `RADIOBOX_AUDIO_OUT=alsa` for qemu dev VM, `null` for non-ALSA guests.
- Slice 8 is complete: Piper TTS runs as `radiobox-piper.service` (Quadlet) on the VM; `POST /speak` synthesises WAV via Piper and plays via `aplay`; voice endpoints speak confirmations and error messages when `RADIOBOX_TTS_ENABLED=true`; dev VM migrated from multipass to Lima QEMU for ALSA passthrough; validated latency ~2.9s wall for a short phrase.

## Order at a glance

```
┌────────────────────────────────────────────────────────────┐
│  A. Stabilise the daily driver                             │
│     Slice 1 — Live-radio URL via DASH manifest [done]     │
├────────────────────────────────────────────────────────────┤
│  B. Reshape the VM to be Pi-shaped                         │
│     Slice 2 — bbc netns + deploy/setup.sh v1 [done]       │
│     Slice 3 — Browser into bbc netns [done]               │
│     Slice 4 — Fastify container + Quadlets [done]         │
├────────────────────────────────────────────────────────────┤
│  C. Migrate responsibilities onto the VM                   │
│     Slice 5 — Orchestrator container on VM (+MCP surface) [done] │
│     Slice 6 — Resolver consolidation (T1/T2 + auth) [done]       │
│     Slice 7 — mpv container; retire LocalMpv/VmMpv [done] │
│     Slice 8 — Piper TTS container [done]                  │
│     Slice 9 — Wake-word architecture + Lima vz CI         │
│     Slice 9.5 — UTM laptop integration (real mic+speaker) │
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
- `resolve_live_radio` now returns the Tier 2 result without a resolver health RTT on the happy path; Tier 3 browser fallback is still covered by tests.
- Host-local `LocalMpv` playback now works through the laptop VM SOCKS tunnel by streaming the BBC live init segment plus current `.m4s` fragments into `mpv` stdin, which avoids the local Homebrew ffmpeg DASH demux limitation.
- Focused validation passed: `level2_tier2_live`, `level3_cli`, default `level4_e2e`, live-pipeline `level4_e2e`, and `cargo test -p radiobox-orchestrator local_mpv`.

**Why it stays first.** Slice 2+ now build on a working daily-driver radio path instead of the old `selectionunavailable` live-radio failure.

---

## Slice 2 — bbc netns foundation (Gluetun) + `deploy/setup.sh` v1

**Goal.** Introduce the two-namespace shape on the dev VM. The `bbc` netns is provided by a Gluetun container that terminates a single NordVPN WireGuard session with kill-switch on. Root netns no longer runs an on-device VPN. The provisioning script and its validation probes are the deliverable. To preserve the daily driver, this slice also lands a small laptop-side shim so `LocalMpv` continues to work after root NordVPN goes away (Option B from the slice-2 design pivot).

**Scope.**
- New `deploy/satellite/setup.sh` (laptop-run, idempotent, mirrors `deploy/vm/deploy.sh` shape and sources `deploy/lib/remote.sh`) that provisions a Ubuntu ARM guest over multipass/ssh transport to:
  - install Podman (single-container scope; full Quadlet adoption stays in slice 4),
  - start a Gluetun container configured for NordVPN UK with kill-switch enabled,
  - bind Gluetun's container netns into `/var/run/netns/bbc` so it shows up as a named netns and can be probed with `ip netns exec bbc …`,
  - leave the root netns with the existing LAN default route,
  - **stop and disable root `nordlynxd`** (single Nord session policy — see Daily-driver shim below).
- Operator prerequisite: a NordVPN access token (or WireGuard credentials) supplied via env file consumed by Gluetun.
- Extract reusable transport/env helpers out of `deploy/vm/deploy.sh` into `deploy/lib/remote.sh`; both `deploy/vm/deploy.sh` and `deploy/satellite/setup.sh` source it. Behaviour of `deploy/vm/deploy.sh` is unchanged.
- Wire `deploy/vm/deploy.sh` to invoke `deploy/satellite/verify.sh` as a prerequisite check; fail loudly (pointing at `setup.sh`) if the bbc netns is missing.
- `deploy/satellite/` becomes the canonical deploy directory; existing `deploy/vm/` is kept until slice 10 retires it.
- Validation probes (laptop-run, exercise the guest):
  - `ip netns exec bbc curl -s https://ifconfig.co/country-iso` returns `GB` (with `ipinfo.io/country` as a fallback endpoint).
  - The same probe from the root netns returns the operator's LAN-exit country (informational, not asserted).
  - `ip netns exec bbc curl -sI <host-lan-ip>` fails (no LAN route in bbc).
  - Gluetun container reports `Connected` and the kill-switch firewall is active.

**Daily-driver shim (Option B).** Root `nordlynxd` is removed in this slice, which would otherwise break two paths:
- **Laptop `LocalMpv` SOCKS tunnel.** The SOCKS proxy moves into the `bbc` netns (small Quadlet-launched proxy container, or `ssh` pre-fork inside bbc). The laptop's `LocalMpv` connects to it via `ssh -L <local>:localhost:<bbc-socks>` — a one-line change to the laptop-side mpv invocation. This shim is retired in slice 7 when LocalMpv itself is deleted.
- **resolver Tier 3 (Chromium).** Loses UK egress; broken until slice 3 moves Chromium into bbc. Tier 3 is fallback-only (slice 1 made `radiobox play radio4` pure Tier 2), so the daily driver still works. On-demand programmes that strictly need Tier 3 will be broken between this slice and slice 3.

**Done when.**
- `deploy/satellite/setup.sh` runs cleanly on the existing dev VM; re-running is a no-op.
- `deploy/satellite/verify.sh` passes all four probes.
- `radiobox play radio4` from the laptop still plays (via the new bbc-side SOCKS proxy reached over ssh).
- Tier 3-dependent flows are documented as known-broken until slice 3.

**Note.** This slice introduces Podman as a runtime dependency a slice earlier than originally planned (was slice 4). The introduction is narrow — one container, one systemd unit — and the broader Quadlet-everywhere adoption still lands in slice 4.

---

## Slice 3 — Browser into `bbc` netns

**Status.** Completed on 2026-04-27.

**Goal.** Playwright-driven Chromium becomes the first resolver resident of the `bbc` netns (= Gluetun's netns). The Fastify HTTP server stays in root netns so the laptop orchestrator can still reach it over the LAN. Restores Tier 3 UK egress, which was deliberately broken in slice 2.

**Delivered.**
- `radiobox-bbc-chromium.service` now runs Chromium in Podman with `--network=container:gluetun`; Chromium stays on `127.0.0.1:9223`, a co-located `socat` relay exposes `0.0.0.0:9222`, and Gluetun publishes `127.0.0.1:9222:9222` into root as the canonical bridge back out of `bbc`.
- resolver now uses `chromium.connectOverCDP('http://127.0.0.1:9222')`, exits on disconnect so systemd restarts it, and `deploy/vm/deploy.sh` verifies the CDP/runtime chain before restarting the service.
- The slice-2 on-demand regression is closed: resolver searches `https://www.bbc.co.uk/sounds/search?q=...`, extracts the Sounds playable-item ID from the programme page, and MediaSelector HLS resolution happens inside the authenticated browser session because direct laptop-side requests still return `selectionunavailable`.

**Scope.**
- `radiobox-bbc-chromium.service` launches the Chromium image with `--network=container:gluetun`, keeping Chromium inside Gluetun's `bbc` namespace while Fastify stays in root.
- Fastify HTTP server and its LAN port stay in root netns.
- A loopback bridge inside the VM lets Fastify/Playwright control the in-netns Chromium over CDP: Chromium stays on `127.0.0.1:9223`, an in-container `socat` relay exposes `0.0.0.0:9222`, and Gluetun port-publishes `127.0.0.1:9222:9222` back into root.
- `deploy/satellite/setup.sh` updated to provision the Chromium-in-bbc systemd unit.
- Validation proves the Chromium container shares Gluetun's namespace inode, CDP is reachable only from root loopback, and BBC Sounds search/play-page resolution works again from the laptop.
│
└── sounds/                            # voice/eval corpus + manifests
- Chromium has no LAN route; egress only via Gluetun → NordVPN UK.
- Laptop orchestrator flow is unchanged.
- Tier 3 fallback (broken in slice 2) is restored end-to-end.

**Risk.** CDP bridge between root-netns Fastify and bbc-netns Chromium is new plumbing. The Gluetun port-map approach is preferred (it's how containers in slice 4 will expose ports out of bbc anyway), but a `socat`-bridged unix socket is the fallback if CDP-over-Gluetun-port-map proves awkward.

---

## Slice 4 — Fastify container + Quadlets [done]

**Status.** Completed on 2026-04-27.

**Delivered.**
- `resolver/Containerfile`: Node 22 bookworm-slim image for the Fastify/control service; no Chromium bundled.
- `resolver/.dockerignore` and `resolver/.env.example` updated with container defaults (`STORAGE_STATE_PATH=/app/bbc-storage-state.json`).
- `deploy/satellite/build-and-push-resolver.sh`: image build/push helper (`podman build` + `podman save | ssh vm podman load`).
- Three Quadlet `.container` files in `deploy/satellite/quadlets/`: `radiobox-gluetun.container`, `radiobox-bbc-chromium.container`, `radiobox-resolver.container` — migrating all three services to Quadlet management in one pass.
- `deploy/satellite/provision-guest.sh`: `install_quadlet_unit` helper that writes Quadlet sources to `/etc/containers/systemd/` and reloads the daemon; legacy `.service` removal steps.
- `deploy/vm/deploy.sh`: collapsed to image build + load + `systemctl restart`; no longer manages its own verify step.
- `deploy/satellite/verify.sh`: Quadlet source presence probes, LAN Fastify reachability probe, legacy `.service` absence probes.
- `resolver/src/browser.ts`: in-process CDP recovery via `scheduleBrowserRecovery()` — no forced `process.exit`, Fastify stays alive through Chromium restarts.
- `resolver/tests/unit/browser.test.ts`: updated for recovery semantics; all 49 unit tests pass.
- Live validations: 4.7 idempotency (re-run of `provision-guest.sh` is a no-op), 8.7 Gluetun cascade (Gluetun restart does not tear down resolver), 8.8 storage-state persistence (BBC session survives a resolver container restart).
- Specs synced: `openspec/specs/resolver-packaging/` (new), `openspec/specs/browser-control/spec.md` (updated), `openspec/specs/network-isolation/spec.md` (updated).

**Goal.** Containerise the Fastify/control side of resolver and migrate the existing Gluetun + Chromium services from slices 2/3 into Podman Quadlet units. Chromium itself is already containerised in slice 3.

**Scope.**
- `Containerfile` for the Fastify/control side of resolver (the Chromium runtime stays in the existing slice-3 image).
- systemd `.container` Quadlet unit; the Chromium-side container joins the `bbc` netns via `--network=container:gluetun` (= shares Gluetun's netns, the canonical container pattern). The Fastify HTTP side stays in root netns (a second container, or a side-service that bridges, depending on which shape is cleanest).
- Migrate Gluetun's slice-2 systemd unit into a Quadlet `.container` file alongside the new resolver one, so both are managed via the same mechanism.
- `deploy/satellite/setup.sh` installs Podman, imports the images, enables Quadlet units.
- Pre-existing systemd unit deleted.

**Done when.** ✓
- `systemctl status resolver.container` is green; Chromium container is in `bbc` netns (via Gluetun); endpoints respond on LAN from root.
- `deploy/satellite/setup.sh` is the only mechanism used to install or upgrade resolver on the VM.
- Images are rebuilt from laptop and pushed (registry or `podman save | ssh ... podman load`) — documented in `deploy/satellite/README.md`.

---

## Slice 5 — Orchestrator container on VM (+ MCP surface completion) [done]

**Status.** Completed on 2026-04-28. Containerfile, .dockerignore, build-and-push-orchestrator.sh, push-orchestrator.sh, Quadlet unit, provision-guest.sh updates, verify.sh probes S-V all landed and validated on the Lima QEMU VM.

**Goal.** The orchestrator moves from laptop to VM and becomes a container. The laptop CLI retargets to the VM's orchestrator HTTP endpoint over the LAN. The MCP tool surface is completed at the same time because the orchestrator's Rust code is where the tool definitions live, and slices 6+ assume a complete surface.

**Scope.**
- `Containerfile` for the Rust orchestrator (statically linked, axum).
- Quadlet unit in root netns on the VM; service talks to Ollama on the Mac Studio over LAN, following the same `deploy/satellite/quadlets/*.container` install pattern established in slice 4.
- Laptop CLI (`radiobox play …`, `radiobox listen …`) becomes a thin HTTP client pointing at `http://vm:port`.
- Complete MCP tools: `play_live_radio`, `play_podcast`, `play_programme`, `search_bbc_sounds`, `playback_control`, `now_playing` — bound to the same schema Gemma sees.
- Dev workflow documented: laptop builds the image, `podman save | ssh vm podman load`, `systemctl reload`.

**Done when.**
- `radiobox play radio4` on the laptop routes CLI → VM orchestrator → (orchestrator runs Tier 2 itself, calls resolver for Tier 3) → URL → VM mpv via the legacy `VmMpv` target. (Orchestrator still holds URLs in this slice; slice 7 removes that.)
- MCP HTTP surface covered by contract tests.
- Ollama calls from the VM reach Mac Studio successfully (LAN health check).

**Note on daily driver.** This is the slice where the laptop stops being the playback endpoint. Expect dev iteration to move to `RADIOBOX_PLAYBACK_TARGET=dryrun` for most changes; audio validation runs against VM mpv where it is acceptably-but-not-great.

---

## Slice 6 — Resolver consolidation [done]

**Status.** Completed on 2026-04-28.

**Delivered.**
- `vm-service/` renamed to `resolver/` across code, image, Quadlet unit, env-file path, and openspec capability. Old `radiobox-vm-service.{container,service}` and `localhost/radiobox-vm-service:*` images removed by the provisioner.
- Tier 1 RSS and Tier 2 MediaSelector clients ported from Rust into TypeScript inside the resolver (`resolver/src/tiers/tier1Rss.ts`, `resolver/src/tiers/tier2MediaSelector.ts`); orchestrator's `tier1_rss.rs`, `tier2_api.rs`, `tier3_browser.rs` deleted.
- Resolver exposes `POST /resolve { kind, name } → { tier, title, stream_url, programme_id?, vpid?, expires_at? }`; orchestrator's `resolve.rs` is now a thin reqwest client against this endpoint.
- Resolver Quadlet (`deploy/satellite/quadlets/radiobox-resolver.container`) joins Gluetun's netns via `Network=container:radiobox-gluetun`; no `PublishPort` of its own. Gluetun publishes `127.0.0.1:3000:3000` (loopback only, not LAN).
- Exclusives auth dissolved: the resolver's MediaSelector call shares the same Node process and cookie jar as the Playwright browser context, so `selectionunavailable` triggers `handleLoginRedirect` and a refreshed-cookie retry — no cross-service handoff. Standing `tier3-exclusives-via-session` change archived as obsolete.
- New verifier probes P/Q/R/R2 assert resolver health, namespace placement, loopback-only listener, and live `/resolve` smoke. Live VM validation tasks 15.1–15.11 all green.
- Specs synced: `resolver-packaging` (new), `content-resolution-service` (new), `vm-service-packaging` (stubbed), `content-resolution`/`browser-control`/`network-isolation` (modified).

**Goal.** Collapse the split where orchestrator calls MediaSelector and resolver drives the browser. Introduce a single resolver service in the `bbc` netns that owns all three tiers. Transitional interim: orchestrator still holds the player, so the resolver returns URLs for now; slice 7 flips that.

**Scope.**
- Rename/repurpose `resolver/` → `resolver/` (container image, systemd unit, openspec capability).
- Fold `radiobox-tiers` Tier 1 RSS + Tier 2 MediaSelector HTTP clients into the resolver (Rust, compiled into the resolver container alongside the Node/Playwright driver; or kept in Node if the language boundary is cleaner there).
- Resolver exposes a narrow interim contract: `POST /resolve { content_ref } → { url }` — callable over LAN this slice; moves to unix socket and retires as the primary path in slice 7.
- Orchestrator's direct MediaSelector calls are deleted; it calls the resolver for URLs instead.
- **Exclusives auth becomes an in-process concern.** Because the resolver holds the BBC session cookies (same container as the browser) and makes MediaSelector calls in the same netns, session-gated exclusives resolve naturally — no cross-service cookie handoff. The standing `tier3-exclusives-via-session` change is collapsed/archived as obsolete.

**Done when.**
- Orchestrator has no knowledge of BBC URLs, cookies, or tier selection beyond the content reference it passes in. It asks the resolver and gets a URL back.
- `radiobox play <BBC Sounds exclusive>` resolves end-to-end.
- Resolver container has no LAN route; egress only via Gluetun → NordVPN UK.

**Note.** The URL-returning contract here is transitional. Shape B (resolver owns playback, orchestrator speaks in content refs) lands in slice 7. This slice deliberately doesn't try to do both reshapings at once.

---

## Slice 7 — Resolver owns playback (mpv as resolver child process) [done]

**Status.** Completed on 2026-04-28.

**Goal.** Flip the resolver contract to shape B: resolver owns playback, orchestrator speaks in logical references only. mpv runs as a child process *inside* the resolver container (not a separate Quadlet) — single `/dev/snd` passthrough, single lifecycle. Stream URLs are no longer the orchestrator's concern. The slice-2 LocalMpv-via-SSH-tunneled-SOCKS shim is retired here.

**Pre-flight spike — done (2026-04-28).** Outcome (a): the Lima qemu dev VM exposes a real `snd_hda_intel` ALSA card via QEMU's `audio.device: coreaudio` passthrough; `mpv --ao=alsa /usr/share/sounds/alsa/Front_Center.wav` plays audibly through the host's CoreAudio sink (verified on `radiobox-lima-spike-qemu`). One provisioning gap surfaced and was fixed: `/dev/snd/*` is `root:audio crw-rw----`, so the guest login user must be in the `audio` group or `mpv --ao=alsa` fails with "cannot find card '0'" despite the kernel seeing the device. `deploy/vm/setup.sh` now does this unconditionally on the qemu branch (previously only on the cloud-kernel-replacement code path). Net result: the dev path uses real ALSA (`RADIOBOX_AUDIO_OUT=alsa`); the `null` fallback is retained only for non-qemu / non-ALSA guests.

**Scope.**
- mpv runs as a child process spawned by the resolver (Node `child_process`), not its own container. Add `AddDevice=/dev/snd` to `radiobox-resolver.container`. A separate mpv Quadlet can be split out later if a reason appears; not now.
- Resolver gains the primary playback API:
  - `POST /play { kind, name }` — resolver resolves internally, spawns/feeds mpv
  - `POST /pause`, `POST /stop`
  - `GET /state` — canonical state (`playing|paused|stopped|loading|error|idle` + position/duration/source)
- `POST /resolve { kind, name } → { stream_url, … }` retained as a debug side door (used by resolver-side tests + ad-hoc poking) but no longer called by the orchestrator on the happy path and not exposed to MCP clients.
- `crates/radiobox-orchestrator/src/playback.rs`: delete `LocalMpv` and `VmMpv` targets; orchestrator's only playback-path call is `resolver.play(content_ref)`. `DryRun` retained for CI regressions (becomes a config flag — "skip the resolver `/play` call and pretend it succeeded").
- Delete `crates/radiobox-orchestrator/src/playback/local_mpv.rs` (DASH manifest parsing + SOCKS-tunnelled mpv stdin path) and `vm_mpv.rs` (the `ssh $VM_SSH mpv …` shell-out).
- **Retire the slice-2 SOCKS shim.** The bbc-side SOCKS proxy on the VM and the laptop's `ssh -L`-based LocalMpv tunnel are deleted alongside `LocalMpv` itself.
- **Transport stays as-is.** Orchestrator↔resolver continues to use `127.0.0.1:3000` via the existing Gluetun port-publish. Both endpoints are on the VM's root loopback (never LAN), so the "URLs never cross the netns boundary" goal is achieved by demoting `/resolve` from the happy path, not by switching to a unix socket. No new shared-Volume plumbing this slice.
- Any test or log that previously inspected the resolved URL on the orchestrator side either calls the debug `/resolve` side door or is moved into resolver-side tests.

**Done when.**
- Orchestrator holds no URLs, no tokens, no tier logic. Its only playback-path call is `resolver.play(content_ref)`.
- `radiobox play radio4` produces audio from the VM's ALSA device (emulated/best-effort on the dev VM; real-quality validation deferred to slice 10 on Pi).
- `PlaybackTarget` enum is a tombstone or deleted; `DryRun` survives only as a config flag.
- No `ssh -L` wrapper exists on the laptop side; `LocalMpv` and `VmMpv` are gone.
- `radiobox play <BBC Sounds exclusive>` still works end-to-end (the slice-6 in-process cookie jar continues to feed mpv's HLS request via mpv's `--http-header-fields` or equivalent).

---

## Slice 8 — Piper TTS container ✓ complete (2026-04-28)

**Goal.** Spoken responses are synthesised locally on the device and played through the same speaker path.

**Scope.**
- `piper` container; Quadlet unit in root netns; `/dev/snd` passthrough.
- Orchestrator acquires a `tts.speak(text)` call that invokes the Piper container and blocks on playback.
- Voice bridge uses `tts.speak` for error reporting and confirmation (e.g. "sorry, I can't reach Radio 4 right now").
- Integration test: orchestrator-issued TTS produces audible output at the VM's ALSA sink.

**Done when.**
- Piper container green; TTS latency measured and documented.
- Orchestrator does not directly shell out to anything for audio output.

**Validation results.**
- `POST /speak` latency: ~200ms synthesis + ~2.7s playback = ~2.9s wall for a short phrase (en_US-amy-low voice).
- Error phrases (~4s for a sentence) also play successfully through the ALSA → coreaudio → Mac speaker path.
- `radiobox say "play Radio 4"` → spoken confirmation audible before resolver returns playing state.
- `radiobox say "play Station Xyzzy"` → JSON error primary (`unknown_entity`), TTS speaks error phrase.
- `RADIOBOX_TTS_ENABLED=false` → clean JSON-only path, no `tts` field in response.
- Dev VM migrated from multipass to Lima QEMU (`radiobox-lima-validate-qemu`) to get `/dev/snd/controlC0` passthrough; multipass hard-codes its QEMU args with no audio device.

---

## Slice 9 — Wake-word architecture + Lima vz CI ✓ complete (2026-04-29)

**Goal.** Land the wake-word service architecture and validate it through a fixture-mode round-trip in CI. Live mic + speaker validation is **out of scope** — it lives in Slice 9.5 (UTM) and Slice 10 (Pi).

**Why narrowed.** Empirical finding during slice work: Homebrew's QEMU 11 on macOS has no input-capable audio backend (`coreaudio` is play-only; no `pa`/`jack`/`sdl` compiled in). A duplex HDA codec on this audiodev fails with `audio: Can not open 'adc' (no host audio driver)`. Lima with QEMU therefore cannot deliver mic into the guest at all, and that's outside this slice's repair radius. UTM, which can pass through CoreAudio bidirectionally, is the right place for laptop-native integration testing — slice 9.5.

**Scope.**
- `radiobox-wakeword` container (Python + OpenWakeWord); Quadlet unit in root netns.
- Symmetric input modes: live ALSA *or* fixture WAV. Fixture is the slice-9 validated path.
- Wake → capture N seconds → POST to orchestrator `/listen` (with `source=wakeword` form metadata) → orchestrator runs the existing voice pipeline → resolver plays.
- Conditional `/dev/snd` passthrough: present on hosts that have it (Pi, UTM, Lima qemu); absent on Lima vz CI. Resolver and Piper Quadlets get the same conditioning so the full stack starts cleanly on vz.
- CI target: a Lima vz guest with no audio HW. Slice's done-when is `deploy/satellite/tests/wakeword-fixture-e2e.sh` exiting 0 against a vz guest.
- Push-to-talk CLI (`radiobox listen <wav>`) preserved as a dev/replay path. The live loop is *not yet* the primary path on the laptop — that ownership transfers in 9.5.

**Done when.**
- `radiobox-wakeword.service` builds, deploys, and starts cleanly on a Lima vz guest with no `/dev/snd`.
- Fixture round-trip on vz: wakeword in fixture mode → orchestrator `/listen` log shows `source=wakeword` → resolver `/state` reports `playing` for `bbc_radio_fourfm`.
- Verifier probes ZW1/ZW2/ZW4 pass on vz; ZW3 (capture device visibility) correctly skips.
- **Canonical dev VM driver flips from qemu to vz.** `deploy/vm/bootstrap_lima_vm.py` and `deploy/vm/VM-REQUIREMENTS.md` document vz as the default; the qemu instance (`radiobox-lima-validate-qemu`) and its slice-9 audio-shim artifacts (`deploy/vm/qemu-shims/`, `deploy/vm/restart-with-mic.sh`, `deploy/vm/share/qemu/`) are retired.
- `openspec validate wake-word-mic-loop` clean.

**Not done in slice 9 (explicit hand-off).**
- "Hey Radiobox, play Radio 4" producing audible Radio 4 on real speakers — Slice 9.5.
- Wake-to-audio latency measurement — Slice 9.5.
- AEC / ducking decisions — Slice 9.5 (with reliability observations from real audio).
- ReSpeaker / Pi I2S mic — Slice 10.

**Delivered.**
- `satellite/` Python service with OpenWakeWord, ALSA + fixture input modes, multipart `/listen` POST carrying `source=wakeword`, `capture_ms`, `wake_confidence`, `wake_model`.
- `radiobox-wakeword` Containerfile + Quadlet; `/dev/snd` + `GroupAdd=audio` made conditional and mirrored into the resolver and Piper Quadlets so the full stack starts cleanly on vz.
- Orchestrator `/listen` accepts the new source metadata in spans/logs without changing the response envelope; unit tests cover both `source=cli` default and `source=wakeword` paths.
- Verifier probes ZW1/ZW2/ZW4 plus the fixture round-trip; ZW3 (capture device visibility) skips when `/dev/snd` is absent.
- `deploy/satellite/tests/wakeword-fixture-e2e.sh` exits 0 against `radiobox-lima-validate-vz`.
- Canonical dev VM driver flipped from qemu to vz: `bootstrap_lima_vm.py` defaults to vz with no `LIMA_AUDIO_DEVICE` / kernel swap; qemu-only artifacts (`deploy/vm/qemu-shims/`, `deploy/vm/restart-with-mic.sh`, `deploy/vm/share/qemu/`) retired; `VM-REQUIREMENTS.md` and `deploy/satellite/README.md` updated.
- Latency intentionally not measured here — fixture mode is not representative; the number lives in Slice 9.5.

---

## Slice 9.5 — UTM laptop integration (real mic + speaker)

**Goal.** Validate the slice-9 architecture end-to-end with real audio on a laptop-hosted UTM VM that emulates the Pi shape. Closes "Hey Radiobox, play Radio 4" at the full integration level before Pi hardware lands. Surfaces wake reliability, latency, and AEC/ducking concerns where the only variable is the audio stack — not Pi I/O quirks.

**Why UTM and not Lima.** UTM uses qemu under its own integration that supports CoreAudio passthrough in both directions (Lima/Homebrew QEMU does not — see Slice 9 narrowing). UTM exposes a "Sound" device in its per-VM settings that bridges the macOS mic and speaker straight into the guest. macOS will TCC-prompt for mic access on first capture — granted once, persists.

**Scope.**
- One-time UTM VM provisioning: install UTM if not present, create a Debian arm64 guest with the same base image as Lima qemu (or close to it), enable Sound device with mic + speaker passthrough.
- Run `deploy/satellite/setup.sh` against the UTM VM via SSH (deploy already supports `VM_PROVIDER=ssh`); install all six containers (Gluetun, Chromium, resolver, orchestrator, Piper, wakeword) just like Lima qemu.
- Switch wakeword to `RADIOBOX_WAKE_INPUT=alsa`; configure capture device and `audio` group membership on the guest user.
- Live validation: speak "Hey Radiobox, play Radio 4" — Radio 4 audible from the laptop speakers, Piper confirmation audible, resolver `state=playing`.
- Record a real-voice fixture from the UTM guest's mic and replace `sounds/wake-play-radio4.wav` so future fixture-mode probes can use a confidence threshold closer to production (currently 0.05 to accommodate synthesized speech).
- Measure wake-to-audio latency end-to-end and record alongside slice-8 Piper latency note (~2.9 s for short phrase).
- Document any wake reliability issues observed during BBC playback (mic picking up speaker output) and use them to inform the AEC mic upgrade decision (ReSpeaker XVF3800 already ordered).
- Decide OQ1 (default wake-word model) and OQ3 (whether wakeword needs `/health`) from `openspec/changes/wake-word-mic-loop/design.md` empirically.

**Done when.**
- UTM VM provisioning is reproducible (a brief runbook in `deploy/utm/README.md` or similar) and runs the full Quadlet stack.
- Live wake-then-play round-trip works end-to-end on UTM with audible output.
- Real-voice fixture committed to the repo; verifier probe ZW4 confidence threshold tightened back toward production.
- Latency number recorded.
- Findings on wake reliability + AEC need captured for slice 10.

**Not done.**
- Pi-specific I2S, GPIO, or audio HAT setup — Slice 10.
- ReSpeaker XVF3800 integration — Slice 10 once the unit arrives.

**Note.** Lima vz remains the CI driver after 9.5; UTM is the laptop-integration / hands-on-dev driver. Daily-driver `radiobox play radio4` continues to work against either VM.

---

## Slice 10 — Pi bringup

**Goal.** Apply the proven `deploy/satellite/setup.sh` to real Pi 5 hardware. Retire the Mac Studio dev VM as a runtime target.

**Scope.**
- Flash Raspberry Pi OS (64-bit) onto the Pi 5.
- Run `deploy/satellite/setup.sh` unchanged; fold any Pi-specific capability branches (audio HAT overlays, GPIO, `vcgencmd` checks) back into the script.
- Attach ReSpeaker mic array + speaker; verify ALSA config.
- Pull container images onto the Pi (including Gluetun) and start Quadlet units. Same Gluetun container, same NordVPN credentials, same kill-switch — no per-network configuration because the VPN runs on-device, not on the household router.
- Orchestrator host moves from VM to Pi; laptop CLI retargets to `http://pi:port`.
- Retire the Mac Studio VM: stop deploying `resolver` / `deploy/vm/`; archive that tree.

**Done when.**
- From the laptop, `radiobox play radio4` plays on the Pi speaker. "Hey Radiobox, play Radio 4" spoken at the Pi works end-to-end.
- `deploy/satellite/setup.sh` runs the same way on the dev VM (still used for dev) and on the Pi (runtime).
- No references to the Mac Studio VM remain in deploy/runtime paths.
- Pi works on any internet-connected network — no router-side VPN configuration required.

---

## Cross-cutting notes

- **Openspec shape.** Each slice should land as one proposal → apply → archive cycle, with a capability delta that reflects the change. Slices 4 (containers), 6 (resolver consolidation), and 7 (playback ownership) are the structurally heaviest; plan design notes accordingly.
- **Daily-driver health.** Between slices, there should always be a working `radiobox play radio4` path. If a slice needs a temporary shim to hold that invariant (e.g. the slice-2 SOCKS-via-SSH-tunnel for LocalMpv, retired in slice 7), note it in the slice's design doc and delete it in the slice that obviates it. Tier 3 fallback is *intentionally* broken between slice 2 (root nordlynx removed) and slice 3 (Chromium moved into bbc); Tier 1/2 paths must keep working throughout.
- **Dev loop after slice 5.** Orchestrator iteration is: `cargo build --target aarch64-unknown-linux-gnu` → build image → `podman save | ssh vm podman load` → `systemctl reload orchestrator.container`. Scripted as `deploy/push-orchestrator.sh`. Audio validation is either VM ALSA (best-effort) or deferred to slice 10 on Pi hardware.
- **Ollama.** Target state treats the inference host as a LAN dependency. Tests should tolerate Ollama being unreachable by returning a clear error at the orchestrator boundary — not by crashing. This is implicit in slices 5 and 9.

## Deferred

- **Piper voice quality tuning** — ship the default voice; tune later.
- **Multi-room / Snapcast** — not on the path.
- **Widevine DRM** — only relevant for a narrow slice of on-demand content; revisit if needed.
- **RISC-V satellite** — experiment; not this plan.
- **Gemma audio-encoder accuracy on real mic input** — will be measured empirically during slice 9; fall-back to `whisper-rs` STT + text-only Gemma is already designed and doesn't require its own slice until evidence demands it.
