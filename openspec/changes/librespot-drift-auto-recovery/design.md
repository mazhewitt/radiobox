# Design: librespot-drift-auto-recovery

## Context

librespot (upstream `giof71/librespot` image, rootful Quadlet unit `radiobox-librespot` on the Pi) drifts out of its Spotify Connect session after long uptimes. Two presentations, both captured in the field:

- **Listed-but-dead**: the device stays in `/v1/me/player/devices` but `PUT /v1/me/player` (transfer) returns 500 (`SpotifyError::Unreachable` at `crates/radiobox-orchestrator/src/spotify/playback.rs`).
- **Wedged reconnect loop** (Loki capture, 2026-07-11): re-`Authenticated` every ~6s, `dealer: Wasn't able to reply to dealer request: channel closed`, `couldn't load context info: context is not available`, spirc holding a stale session. In this state the device drops out of the list, so `DeviceNotFound` auto-reclaim (`spotify-speaker-reclaim`) fires — but the 750ms device poll (`reclaim.rs`, 20s window) is satisfied by the *dying* pre-restart process re-registering mid-loop, and a wedged librespot ignores SIGTERM so the actual restart takes the full 10s kill timeout. The transfer retry hits the zombie, 500s, and the user hears a spoken failure ~10s before the box self-heals.

Constraints:

- librespot is an upstream image: no `/health` endpoint, no heartbeat file, no self-exit watchdog can be added inside it. The `container-self-healing` `HealthCmd` pattern is structurally blind here (process alive, device often still listed).
- The only in-container-invisible-but-host-visible drift signal is librespot's own journal output; the only orchestrator-visible signal is transfer behaviour through the kitchen account's Web API session.
- The orchestrator is containerized and cannot run `systemctl`; host actions go through the established privilege-separated sentinel → `.path` → oneshot pattern. Two such triggers already exist: **reclaim** (credential restore + restart, for hijack) and **force-stop** (restart only, from `spotify-degraded-stop`).

## Goals / Non-Goals

**Goals:**

- Recover a drifted librespot before a user turn fails (proactive), and when a turn does hit drift, recover within that turn instead of speaking an error while the fix is already in flight (reactive).
- Fix the reclaim race: never declare "re-registered" on evidence produced by the dying pre-restart process.
- Keep restart safety: no restarts of a healthy unit mid-playback, no thrash during a Spotify-side outage.

**Non-Goals:**

- Token revocation handling (covered by `.scratch/spotify-refresh-token-revoked` work: /health surfacing + self-heal reload, already landed).
- Fixing librespot upstream or replacing the image.
- Dev-VM parity for the watcher (the VM runs the Web API mock and no librespot; watcher is prod-Pi only).

## Decisions

### D1 — Proactive detection is a host-side journal watcher, not a container healthcheck

A small host service (`radiobox-librespot-driftwatch`, shell script + systemd unit, deployed by Ansible next to the reclaim/force-stop units) follows `journalctl -u radiobox-librespot -f` and matches the drift signature: **N re-`Authenticated` lines within a W-second window** co-occurring with `dealer` channel-closed errors (start at N=3, W=90s; tune from Loki data). On match, after a cooldown check, it restarts `radiobox-librespot`.

*Why over alternatives:* an in-container `HealthCmd` cannot see drift (upstream image, process healthy); orchestrator-side polling of `/v1/me/player/devices` can't distinguish drifted-but-listed from healthy without issuing side-effectful transfers. The journal signature is the one signal that is specific to the wedged state and free to observe. The watcher runs on the host, so no privilege-separation plumbing is needed for its restart.

*Restart safety:* the signature (rapid re-auth loop) does not occur during healthy playback, so false positives are structurally unlikely; a cooldown (default 10 min) plus the unit's existing `StartLimitBurst` guard bound the blast radius of a Spotify-side outage that mimics the signature.

### D2 — Reclaim completion is proven by a host-written stamp, not by device reappearance alone

The 07-11 race exists because device-list presence cannot distinguish the dying old process from the restarted one. The reclaim (and force-stop) oneshot scripts gain one line: after `systemctl restart radiobox-librespot` returns, write a **completion stamp** (mtime-bearing file in the existing shared sentinel directory). `ReclaimClient` (`crates/radiobox-orchestrator/src/reclaim.rs`) records the signal time and accepts "re-registered" only when **stamp mtime > signal time AND device is listed**. `systemctl restart` returns only after the old process is gone and the new one is started, so presence after the stamp is evidence of the new session.

*Why over alternatives:* a fall-then-rise probe (require observed absence before presence) would not have helped — absence was already observed before the old process re-registered. Web API session identifiers are not exposed on the devices endpoint, so the stamp is the cheapest truthful signal, and it reuses the already-provisioned shared volume.

### D3 — Transfer-500 after reclaim is retryable within the window, not terminal

In `skills/spotify.rs`, when the post-reclaim retried play fails its transfer with a 5xx, the orchestrator keeps polling (stamp + device, per D2) for the remainder of the 20s reclaim window and retries the play **once more**. Field data shows the fresh librespot is up ~10s after SIGKILL, comfortably inside the window. Bounded at two total retries per turn — no loops.

### D4 — Reactive drift recovery reuses the restart-only (force-stop) trigger, not reclaim

A user-initiated play whose transfer 500s against a *listed* device is drift, not hijack: credentials are fine, so the credential-restoring reclaim oneshot is the wrong tool. The orchestrator signals the existing restart-only trigger (from `spotify-degraded-stop`), then waits on its completion stamp + device presence and retries once, sharing the D2/D3 machinery. Background ducking calls stay log-and-continue (same carve-out as reclaim).

## Risks / Trade-offs

- [Drift signature too narrow/too broad] → thresholds (N, W) are config in the watcher script's env file; Loki retains the historical incidents to tune against. Too-broad worst case is a cooldown-bounded extra restart.
- [Watcher restarts librespot during genuine Spotify outage] → cooldown + `StartLimitBurst` settle the unit to `failed`, observable via `device-health`; no user-facing regression versus today (Spotify was down anyway).
- [Stamp file skew] → stamp and signal-time comparison both use the Pi's clock via file mtimes on the same filesystem; no cross-host clock involved.
- [Longer worst-case turn latency] → the second retry can add up to ~10s to an already-failing turn; acceptable versus speaking a false failure. The reclaim window stays 20s total.
- [Hard to reproduce for verification] → unit-test the watcher against replayed journal fixtures from the 07-11 capture; wiremock sequences (listed→500→stamp→listed→204) cover the orchestrator paths; live drift validation happens opportunistically via Loki after deploy.

## Migration Plan

Additive: new watcher script/unit + one-line stamp addition to the reclaim/force-stop oneshots (Ansible `quadlet_install`/host-units templates — edit the `.j2` sources, not `deploy/satellite/quadlets`), plus orchestrator changes. Normal `make update-pi`; no data migration. Rollback = disable the watcher unit and revert the orchestrator; the stamp is ignored by old code.

## Open Questions

- Exact signature thresholds (N re-auths / W seconds) — pick from the 07-11 Loki capture during implementation; keep configurable.
- Whether the watcher should also match the listed-but-500 presentation's journal shape (`Connection to server closed` churn without re-auth loop) — defer unless the fixtures show a clean signature; the reactive path (D4) covers it meanwhile.
