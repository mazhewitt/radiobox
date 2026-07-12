# spotify-speaker-reclaim — delta

## MODIFIED Requirements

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
