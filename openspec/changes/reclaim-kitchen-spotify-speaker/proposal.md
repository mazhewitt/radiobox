## Why

The kitchen Spotify Connect receiver (`Radiobox`, a librespot container) advertises itself on the LAN via zeroconf, so any household member can select it in their phone's Spotify device picker. When they do, librespot rebinds to **their** Spotify account and the kitchen account is evicted — the device vanishes from the kitchen account's `/v1/me/player/devices`, so the orchestrator gets `DeviceNotFound` and speaks "The kitchen speaker isn't online for Spotify." Today the only recovery is to physically pick up a phone signed into the kitchen account and re-select `Radiobox`. We want the orchestrator to reclaim the speaker by voice, with no phone. (Phase 2, Spotify playback; Pi target plus UTM dev mirror; no content tier involved.)

## What Changes

- Keep family casting enabled (zeroconf discovery stays on) — but give the orchestrator the ability to **reclaim** the `Radiobox` device back to the kitchen account on demand.
- Add a reclaim mechanism: re-authenticate librespot as the kitchen account by restoring a known-good kitchen credential blob into librespot's cache and restarting the librespot unit. (A bare restart is insufficient — a zeroconf takeover overwrites librespot's live credential cache, so whoever last grabbed it would be reinstated.)
- Add a host-side trigger so the **containerized** orchestrator can drive the credential restore + `radiobox-librespot` restart it cannot perform from inside its own container.
- **Auto-reclaim:** when a user-initiated `play_spotify` hits `DeviceNotFound`, the orchestrator reclaims, waits for `Radiobox` to re-register on the kitchen account, and retries the play once before falling back to the spoken error. Background ducking pause/unpause calls stay best-effort and do NOT trigger reclaim.
- **Voice command:** an explicit "take back / reset the kitchen speaker" utterance that reclaims and speaks a confirmation.
- Deploy: store and place the kitchen credential blob as a managed secret, and install the host trigger unit(s). **BREAKING (deploy):** adds new systemd unit(s) and a shared volume → requires a from-scratch deployment, not a value-only redeploy.

## Capabilities

### New Capabilities
- `spotify-speaker-reclaim`: re-binding the kitchen `Radiobox` Connect device to the kitchen account from the orchestrator (credential restore + librespot restart), the host trigger that lets the container drive it, the auto-reclaim-and-retry behaviour on `DeviceNotFound`, and the explicit reclaim voice command.

### Modified Capabilities
- `spotify-playback`: the "Device not found returns a spoken error" requirement changes — a user-initiated play SHALL attempt a reclaim-and-retry before speaking the error; the spoken error remains the terminal fallback when reclaim does not restore the device.

## Impact

- **Rust orchestrator** (`radiobox-orchestrator`): new reclaim module; `play_spotify` `DeviceNotFound` path wired to reclaim+retry; new reclaim voice skill (claim regex + dispatch + spoken confirmation); possibly an MCP tool surface entry.
- **Deploy/Ansible**: kitchen librespot credential blob added as a sops-managed secret and rendered to the Pi (mode `0600`, root-owned); new host systemd unit(s) (e.g. a `.path`-watched oneshot) that restore the blob and `systemctl restart radiobox-librespot`; a shared sentinel volume between the orchestrator container and the host; `quadlet_install` / `env_rendering` templates.
- **librespot Quadlet**: discovery stays enabled; unit unchanged except possibly a read-only credential-cache mount if the simpler restart-only variant is chosen (see design).
- **Testing**: structural bootstrap change (new units + volume) → `make test-from-scratch-deployment` required.
- **Out of scope**: disabling zeroconf discovery (the "lock to kitchen account" alternative), and any change to the Spotify Web API token / PKCE auth.
