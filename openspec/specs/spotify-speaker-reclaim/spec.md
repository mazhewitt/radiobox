# spotify-speaker-reclaim Specification

## Purpose
TBD - created by archiving change reclaim-kitchen-spotify-speaker. Update Purpose after archive.

This capability is a sibling of `spotify-degraded-stop`: both are privilege-separated host triggers driven by the orchestrator, but they are distinct units with distinct sentinels. Reclaim fires on `DeviceNotFound` and restores the kitchen credential blob before restart; force-stop fires on `Degraded` and is restart-only (no credential restore). See `spotify-degraded-stop` for the force-stop side.
## Requirements
### Requirement: Orchestrator can reclaim the kitchen Connect device to the kitchen account

The orchestrator SHALL be able to reclaim the `Radiobox` Spotify Connect device to the household's kitchen Spotify account without a phone, recovering from a state where another account has taken the device over via the LAN Spotify Connect device picker. Reclaim SHALL re-authenticate the `radiobox-librespot` container as the kitchen account (so `Radiobox` re-registers in the kitchen account's `/v1/me/player/devices` and the foreign session is evicted) by ensuring librespot's credential cache holds the kitchen credentials and restarting the librespot unit. The orchestrator SHALL NOT attempt to recover via a Spotify Web API transfer, because a hijacked device is absent from the kitchen account's device list and cannot be targeted.

#### Scenario: Reclaim re-binds a hijacked device to the kitchen account

- **GIVEN** a family member has selected `Radiobox` from their phone, so librespot is bound to their Spotify account and `Radiobox` is absent from the kitchen account's `/v1/me/player/devices`
- **WHEN** the orchestrator performs a reclaim
- **THEN** the `radiobox-librespot` unit is restarted with the kitchen credentials in its cache
- **AND** librespot auto-connects to Spotify as the kitchen account on startup
- **AND** `Radiobox` reappears in the kitchen account's `/v1/me/player/devices`
- **AND** the foreign account's session on the device is evicted

### Requirement: Reclaim restores a known-good kitchen credential blob before restart

Because a Spotify Connect takeover overwrites librespot's live credential cache with the foreign account's credentials, reclaim SHALL NOT rely on a bare restart. Reclaim SHALL guarantee that the credentials librespot loads on the reclaim restart are the kitchen account's, either by restoring a saved kitchen credential blob into the cache before restart, or by keeping the kitchen credential file mounted such that takeovers cannot persist over it. The saved kitchen credential blob SHALL be treated as a secret (root-owned, mode `0600`) and SHALL be provisioned by deployment, not generated at runtime.

#### Scenario: Bare restart alone does not reclaim after a takeover

- **GIVEN** a takeover has overwritten librespot's on-disk `credentials.json` with the foreign account's credentials
- **WHEN** the reclaim ensures the kitchen credential blob is in place and then restarts librespot
- **THEN** librespot authenticates as the kitchen account, not the foreign account
- **AND** a restart that did NOT restore the kitchen blob would instead reconnect as the foreign account

#### Scenario: Kitchen credential blob is provisioned as a managed secret

- **WHEN** the deployment provisions the Pi
- **THEN** the kitchen librespot credential blob is placed at a root-owned path with mode `0600`
- **AND** the blob is sourced from the encrypted inventory (sops), not committed in plaintext

### Requirement: A failed user-initiated Spotify play triggers reclaim and one retry

When a user-initiated `play_spotify` cannot find the `Radiobox` device (`DeviceNotFound` / `NoActiveSession` on the device lookup), the orchestrator SHALL trigger a reclaim, wait for `Radiobox` to re-register in the kitchen account's `/v1/me/player/devices` up to a bounded timeout, and then retry the play. The orchestrator SHALL NOT accept `Radiobox` as re-registered on device-list presence alone: it SHALL additionally require evidence that the host-side librespot restart signalled by this reclaim has completed (the trigger unit's completion stamp postdating the signal), so that the dying pre-restart librespot re-registering mid-shutdown cannot satisfy the probe. If the retried play's transfer fails with a 5xx while the reclaim window has time remaining, the orchestrator SHALL continue polling and retry the play exactly once more within the window (at most two retries per turn). If the device does not return — or the final retry fails — within the timeout, the orchestrator SHALL speak the existing offline error ("The kitchen speaker isn't online for Spotify.") as the terminal fallback. Background audio-ducking `pause`/`unpause` calls (e.g. on listening start) SHALL NOT trigger reclaim; they remain best-effort and log-and-continue.

#### Scenario: Auto-reclaim restores the device and the retried play starts

- **WHEN** the user utters "play the Beatles on Spotify"
- **AND** `GET /v1/me/player/devices` does not include `Radiobox` (device hijacked)
- **THEN** the orchestrator triggers a reclaim
- **AND** polls until the restart-completion stamp postdates the signal AND `Radiobox` reappears, within the timeout
- **AND** retries the play once, which transfers to and starts playback on `Radiobox`
- **AND** no offline error is spoken

#### Scenario: The dying pre-restart librespot cannot satisfy the re-registration probe

- **GIVEN** a wedged librespot is in a reconnect loop and re-registers `Radiobox` while ignoring SIGTERM, before the host restart has completed
- **WHEN** the orchestrator polls after signalling reclaim
- **THEN** device-list presence without a post-signal completion stamp is NOT treated as re-registered
- **AND** the orchestrator keeps polling instead of retrying the play against the zombie session

#### Scenario: Transfer failure on the post-reclaim retry is retried within the window

- **WHEN** the post-reclaim retried play fails its transfer with HTTP 500
- **AND** the reclaim window has time remaining
- **THEN** the orchestrator resumes polling for the completion stamp and device presence
- **AND** retries the play exactly once more when they are satisfied
- **AND** speaks no error if that retry succeeds

#### Scenario: Reclaim does not restore the device within the timeout

- **WHEN** a user-initiated `play_spotify` finds no `Radiobox` device
- **AND** after triggering reclaim the completion stamp and device presence are not both satisfied within the timeout
- **THEN** the orchestrator speaks "The kitchen speaker isn't online for Spotify."
- **AND** issues no `PUT /v1/me/player/play` and no `PUT /v1/me/player` transfer

#### Scenario: Background ducking failure does not trigger reclaim

- **WHEN** a listening-start `pause` (audio duck) call fails with `DeviceNotFound`
- **THEN** the orchestrator logs the failure and continues
- **AND** does NOT trigger a reclaim or restart librespot

### Requirement: Explicit reclaim voice command

The orchestrator SHALL accept an explicit voice command to reclaim the kitchen speaker (utterances of the form "take back / reclaim / reset the kitchen speaker" and close natural variants). The command SHALL trigger a reclaim and speak a confirmation when `Radiobox` returns to the kitchen account, or the offline error when it does not. The claim surface SHALL be narrow enough not to collide with the zone, light-control, or volume skills.

#### Scenario: Voice command reclaims and confirms

- **WHEN** the user utters "take back the kitchen speaker"
- **THEN** the orchestrator triggers a reclaim
- **AND** on `Radiobox` reappearing in the kitchen account's device list within the timeout, speaks a confirmation (e.g. "OK — the kitchen speaker is back.")

#### Scenario: Voice command surfaces failure

- **WHEN** the user utters "reclaim the kitchen speaker"
- **AND** reclaim does not restore `Radiobox` within the timeout
- **THEN** the orchestrator speaks "The kitchen speaker isn't online for Spotify."

### Requirement: Reclaim is privilege-separated from the orchestrator container and rate-limited

The containerized orchestrator cannot restart a host systemd unit or write the host-owned librespot cache directly. Reclaim SHALL be driven through a privilege-separated host trigger (the orchestrator signals intent into a shared location; a host-side unit performs the credential restore and `systemctl restart radiobox-librespot`). The host trigger SHALL be idempotent and rate-limited with a cooldown so repeated signals or an auto-reclaim path cannot restart librespot in a tight loop; the librespot unit's existing restart-storm guard remains the backstop.

#### Scenario: Orchestrator signals reclaim without host privilege

- **WHEN** the orchestrator initiates a reclaim
- **THEN** it signals the host trigger via the shared mechanism rather than executing `systemctl` or writing the cache volume itself
- **AND** the host-side unit performs the credential restore and librespot restart

#### Scenario: Reclaim cooldown prevents restart storms

- **WHEN** reclaim is signalled repeatedly within the cooldown window
- **THEN** the host trigger restarts librespot at most once per cooldown
- **AND** additional signals within the window are ignored until the cooldown elapses

