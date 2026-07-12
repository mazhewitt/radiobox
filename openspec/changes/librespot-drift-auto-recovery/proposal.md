# Proposal: librespot-drift-auto-recovery

## Why

After hours-to-days of uptime the librespot Connect receiver on the kitchen Pi drifts out of its Spotify session: the device may still be *listed* in `/v1/me/player/devices` while transfers 500, or it wedges in a reconnect loop (re-`Authenticated` every ~6s, `dealer … channel closed`). Either way "play X on Spotify" fails — a hard, recurring, user-facing outage on a primary content source, and it self-inflicts overnight so it hits first thing in the morning. A live recurrence (2026-07-11, Loki) also exposed a race in the existing auto-reclaim: the 750ms device-list poll was satisfied by the *dying* old librespot re-registering in its reconnect loop, the transfer retry hit that zombie and got a 500, and the user heard "Spotify isn't reachable" ~10s before the restart actually completed and self-healed. Promotes `.scratch/librespot-connect-session-drift` (ready-for-agent, epic: self-healing-unattended-operation).

## What Changes

- **Proactive drift detection (host-side).** A host-side watcher detects the now-known drift signature in the librespot journal (dealer channel-closed / rapid re-auth reconnect loop) and restarts `radiobox-librespot` before a user turn ever hits the drifted session. Cooldown-guarded so a Spotify-side outage cannot thrash the unit; must not restart on healthy mid-playback traffic. librespot is an upstream image we don't control, so this cannot be an in-container `HealthCmd` (the process stays alive and the device stays listed — the `container-self-healing` pattern is blind to drift).
- **Reclaim race fix (orchestrator).** The post-reclaim device probe SHALL NOT accept the dying pre-restart librespot as "re-registered": require evidence of the *restarted* process (device absence observed after signalling, or the restart completing) before retrying. A transfer 500 on the post-reclaim retry becomes retryable within the remaining reclaim window (one more retry after continued polling) instead of terminal.
- **Reactive drift recovery on transfer-500.** A transfer 500 against a *listed* device on a user-initiated play (the listed-but-drifted presentation) SHALL trigger the same restart-and-retry-once path that `DeviceNotFound` already gets, instead of speaking the unreachable error immediately.

## Capabilities

### New Capabilities

- `spotify-connect-drift-recovery`: detection and automatic recovery of a drifted/wedged librespot Connect session — proactive (journal drift-signature watcher → cooldown-guarded restart) and reactive (transfer-500 against a listed device → restart + single retry) — without operator SSH and ideally before any user turn fails.

### Modified Capabilities

- `spotify-speaker-reclaim`: the "failed play triggers reclaim and one retry" requirement changes — the re-registration probe must not be satisfiable by the dying pre-restart librespot, and a transfer failure on the post-reclaim retry is retryable within the reclaim window rather than terminal.

## Impact

- **Orchestrator (Rust, Pi):** `reclaim.rs` (probe semantics), `spotify/playback.rs` + `skills/spotify.rs` (transfer-500 handling on user-initiated plays).
- **Deploy (Ansible → Pi):** new host-side drift-watcher unit for `radiobox-librespot` (journal-follow + cooldown restart), quadlet_install/verify roles; rides the existing restart-storm guard, distinct from the reclaim and force-stop sentinel units.
- **Content tiers / targets:** Spotify only (no BBC tiers involved); prod Pi is the target — the dev VM runs the Web API mock and no librespot, so VM coverage is unit/mock-level plus the existing `spotify-dev-mock` surface.
- **Verification:** drift is slow to reproduce naturally; the log signature gives the watcher a testable input (replayed journal lines), and the reclaim-race fix is testable against wiremock device/transfer sequences.
