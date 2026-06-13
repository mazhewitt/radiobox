## Context

The kitchen Spotify Connect receiver is a `radiobox-librespot` Quadlet container (librespot 0.8.0, `giof71/librespot` image, root systemd unit, `Network=host`). It advertises a Connect device named `Radiobox` via zeroconf (`--zeroconf-backend libmdns`) and also holds a cloud session for the kitchen account using credentials cached in the `radiobox-librespot-cache` named volume (`/var/cache/librespot/credentials.json`).

The orchestrator (`crates/radiobox-orchestrator`, Rust/axum, its own container on port 8080) controls Spotify through the Web API as the kitchen account, addressing the device by `name == "Radiobox"` looked up fresh on every play (`crates/radiobox-orchestrator/src/spotify/playback.rs`). The mapping `DeviceNotFound`/`NoActiveSession` → spoken `"The kitchen speaker isn't online for Spotify."` lives in `crates/radiobox-orchestrator/src/skills/spotify.rs` (`map_spotify_error_ctx`, constant `SPOTIFY_SPEAKER_OFFLINE`).

Field-observed failure: a family member selecting `Radiobox` from their phone's device picker performs a zeroconf `addUser` handshake; librespot switches its active session to that account **and overwrites the cached `credentials.json`** with the foreign account's reusable credentials (cache mtime tracks each picker switch). The kitchen account is evicted from `Radiobox`'s Connect ownership and the device disappears from the kitchen account's `/v1/me/player/devices`, producing `DeviceNotFound`.

Constraints: the orchestrator runs unprivileged inside a container and cannot, from there, write the host-owned cache volume or `systemctl restart` a host unit. Solo-developer project; prefer mechanisms that match existing systemd/Quadlet patterns over new long-running services.

## Goals / Non-Goals

**Goals:**
- Reclaim `Radiobox` to the kitchen account from the orchestrator with no phone — via voice and automatically on a failed kitchen play.
- Keep family casting working (zeroconf discovery stays on).
- Survive a takeover that has corrupted the live credential cache.

**Non-Goals:**
- Disabling zeroconf discovery (the "lock to kitchen account" alternative — explicitly rejected for this change).
- Changing the Spotify Web API token / PKCE auth flow (`spotify-auth`, `spotify-token.json`).
- Preventing takeovers or arbitrating contention beyond "the orchestrator can take it back."
- Reclaiming to any account other than the kitchen account.

## Decisions

### D1 — Reclaim = re-authenticate librespot as the kitchen account, not a Web API transfer
A Web API "transfer playback to Radiobox" is impossible while hijacked: the device is absent from the kitchen account's device list, so there is no `device_id` to target. The only lever is librespot itself. librespot reads `credentials.json` at startup and auto-connects to the cloud as that account, re-registering the device and evicting the foreign session. So reclaim is fundamentally **(ensure cache holds kitchen creds) + (restart librespot)**.

### D2 — A known-good kitchen credential blob is required (bare restart is unsafe)
Because a takeover overwrites the live cache, restarting alone would reconnect as the hijacker. We keep a separate, deploy-managed kitchen blob and ensure it is the credentials librespot loads on the reclaim restart. Two implementation variants:

- **D2a (recommended to try first) — read-only kitchen credentials mount.** Bind-mount the kitchen `credentials.json` read-only over `/var/cache/librespot/credentials.json`. Takeovers run in-memory (family playback still works) but cannot persist, so the on-disk creds stay kitchen and a plain `systemctl restart radiobox-librespot` always reclaims. The host trigger then only needs to restart the unit. **Risk to verify:** librespot 0.8 behaviour when it cannot write the cache after a zeroconf login (warning vs fatal). Gate adoption on a UTM test.
- **D2b (fallback) — restore-then-restart.** Host trigger copies the saved kitchen blob into the cache volume (`install -o root -g root -m 600`) and then restarts the unit. Works regardless of librespot's read-only tolerance; costs a host-side write step.

Chosen approach: implement D2b as the robust baseline; adopt D2a as a simplification if the UTM test shows librespot tolerates a read-only cache.

### D3 — Host trigger: a sentinel file watched by a systemd `.path` oneshot
The orchestrator drops a sentinel file into a volume shared with the host; a host `radiobox-librespot-reclaim.path` unit watches it and runs a `radiobox-librespot-reclaim.service` oneshot that performs D2b (restore blob, restart librespot) then clears the sentinel. Rationale: no in-container privilege, no new long-running daemon, decoupled and auditable, and it matches the project's existing systemd/Quadlet idioms (cf. gluetun `ExecStartPost` recovery in `container-self-healing`).

Alternatives considered: (a) expose the systemd D-Bus / podman socket into the orchestrator container — more privilege and coupling; (b) a small privileged host HTTP endpoint — another service to run and secure. The `.path`+oneshot is the least machinery.

The oneshot SHALL be idempotent and rate-limited (e.g. refuse to re-fire within a short cooldown) so repeated sentinels or an auto-reclaim loop cannot storm librespot; the unit's existing `[Unit]` `StartLimit*` guard remains the backstop.

### D4 — Auto-reclaim only on the user-initiated play path
On `DeviceNotFound` from a user `play_spotify`, the orchestrator fires the reclaim trigger, polls `GET /v1/me/player/devices` for `name == "Radiobox"` up to a bounded timeout (≈ librespot cold-connect time, a few seconds, with a small poll interval), and on success retries the play exactly once. If the device does not return within the timeout, it speaks the existing `SPOTIFY_SPEAKER_OFFLINE` error. Background ducking `pause`/`unpause` calls (`listening_start` etc.) stay best-effort and MUST NOT trigger reclaim — they already log-and-continue, and they fire too often to safely restart librespot.

### D5 — Explicit reclaim voice command
A new lightweight skill/intent claims utterances like "take back / reclaim / reset the kitchen speaker" and fires the same trigger, speaking a confirmation on success ("OK — the kitchen speaker is back.") or the offline error on failure. Claim surface kept narrow to avoid colliding with zone/lights/volume skills. Implementation parallels existing small skills under `crates/radiobox-orchestrator/src/skills/`.

### D6 — Kitchen blob provenance and freshness
The kitchen `credentials.json` is captured while the kitchen account legitimately owns the device and stored as a sops-managed secret (`deploy/ansible/inventory/group_vars/pi.sops.yml`), rendered to the Pi by `env_rendering` to a root-owned `0600` path (e.g. `/var/lib/radiobox/spotify/librespot-kitchen-credentials.json`), mirroring how `spotify-token.json` is handled. The blob is `auth_type: 1` reusable credentials and is expected to be long-lived. Optional refinement (deferred): have the orchestrator re-snapshot the live cache whenever it confirms a kitchen-owned session, keeping the blob self-healing — deferred because it needs host read access and is not required for the core flow.

## Risks / Trade-offs

- **Saved kitchen blob goes stale** (Spotify invalidates the reusable credentials) → reclaim restart fails to authenticate and the device never returns; the orchestrator falls back to the spoken error (no worse than today). Mitigation: blob is long-lived `auth_type:1`; document a refresh path (re-capture via the kitchen phone once, like first-boot pairing); consider the self-snapshot refinement later.
- **librespot rejects a read-only cache (D2a)** → adopt D2b. Mitigation: gate D2a on an explicit UTM test; ship D2b by default.
- **Reclaim interrupts a family member's music** → this is intended for an explicit command and for a kitchen voice play (kitchen voice wins the kitchen speaker), but is abrupt. Mitigation: scope auto-reclaim to the user-initiated play path only (D4); the family session can simply re-cast afterwards.
- **Reclaim storm** (repeated `DeviceNotFound` or rapid voice commands restarting librespot) → Mitigation: oneshot cooldown (D3), single retry per play (D4), and the unit's `StartLimitIntervalSec=300s/StartLimitBurst=10` guard.
- **Secret sprawl** — a second Spotify credential artifact on the Pi → Mitigation: same sops + `0600` + root-owned handling as the existing token; documented in deploy.
- **Structural deploy** (new units + shared volume) → Mitigation: covered by `make test-from-scratch-deployment`; nothing here is a value-only redeploy.

## Migration Plan

1. Capture the current kitchen `credentials.json` (kitchen account owns the device now) and add it to the sops vault.
2. Land orchestrator code (reclaim trigger client, `DeviceNotFound`→reclaim+retry, voice skill) behind the trigger mechanism.
3. Add deploy artifacts: rendered kitchen blob, shared sentinel volume, `radiobox-librespot-reclaim.{path,service}` units; on the Pi keep discovery enabled.
4. `make test-from-scratch-deployment` (UTM), including the D2a read-only-cache probe.
5. Pi validation: take over from a second phone, then confirm both the voice command and auto-reclaim restore `Radiobox` to the kitchen account.
6. Rollback: remove the reclaim units and the `DeviceNotFound`→reclaim wiring; behaviour reverts to the current spoken error. No data migration.

## Open Questions

- D2a vs D2b: does librespot 0.8 tolerate a read-only credential cache after a zeroconf login? (Resolve via UTM test; default to D2b until proven.)
- Confirm the orchestrator's Web API token is the same kitchen account as the librespot blob (`1x4hfm5knxrmd2mgd9u3ibtlk`) — verify when the device is kitchen-owned that the orchestrator enumerates it, before relying on auto-retry.
- Reclaim timeout/poll budget: measure librespot cold connect-and-register time on the Pi to set the device-reappear timeout.
- Should the auto-reclaim be silent (no speech until the retried play starts) or emit a brief "one moment" — default silent to keep the music-is-the-ack contract.
- Exact claim phrasing for the voice command and whether it also needs an aggregator (ASR-degraded) path entry.
