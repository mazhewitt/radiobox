## ADDED Requirements

### Requirement: An autonomous driftwatch restart resumes in-progress Spotify playback

After the host watcher successfully restarts `radiobox-librespot`, it SHALL notify the orchestrator by POSTing `{"event":"restarted","cause":"driftwatch"}` to the orchestrator's loopback `POST /spotify/event`, fire-and-forget with a 5 s client timeout. It SHALL NOT notify after a failed restart.

The orchestrator SHALL record every Spotify pause it issues itself (the listen-window pause, voice pause/stop). A librespot `paused` or `stopped` event that does not arrive within a short correlation window after one of the orchestrator's own pauses SHALL count as a user pause. Every `paused`/`stopped` event SHALL record the time playback left `playing`. A later `playing` event SHALL clear that time and any user pause. These events SHALL NOT change the end-of-listen resume: the orchestrator's own wake-window pause never counts as a user pause.

On a `restarted` event the orchestrator SHALL resume only when all of these hold:
- Spotify was the current provider;
- playback was playing, or had left playing no more than 2 minutes before the signal;
- no user pause (app event, voice pause, or voice stop) occurred since playback was last playing. A voice pause or stop counts even when its Spotify call failed (for example against the drifted device).

A librespot that was killed without emitting any event still counts as playing. There is no time-of-day restriction.

To resume, the orchestrator SHALL wait (within the reclaim poll budget) for `Radiobox` to be listed in the kitchen account's device list, then transfer playback with `PUT /v1/me/player {device_ids:[<id>], play:true}`, relying on Spotify's server-side context and position. If a listen window is open when the event arrives, or opens while the orchestrator waits for the device, the orchestrator SHALL NOT transfer while it is open; it SHALL wait for it to close and apply the conditions to the state the turn left. If the device does not relist in time or the transfer fails, the orchestrator SHALL give up and log one WARN. Giving up SHALL clear its playback state to stopped (no current provider to pause or resume) only if Spotify is still the current provider and the playback state is unchanged since the conditions were checked; a user action in the meantime SHALL be left in place. Every outcome SHALL be logged with a `spotify.autoresume` marker (`ok`, `skipped_guard`, `device_timeout`, `transfer_failed`).

#### Scenario: Restart while playing resumes once the device is listed

- **GIVEN** Spotify is the current provider and playing
- **WHEN** the orchestrator receives `restarted`
- **AND** `Radiobox` is listed in the device list
- **THEN** the orchestrator issues `PUT /v1/me/player` with `{"device_ids":["<id>"],"play":true}`
- **AND** logs `spotify.autoresume=ok`

#### Scenario: The orchestrator's own wake-window pause does not block the resume

- **GIVEN** Spotify is playing and a wake opens a listen window, which pauses Spotify
- **AND** librespot reports `paused` right after that pause
- **WHEN** the listen window ends
- **THEN** the end-of-listen resume is issued as before
- **AND** a later `restarted` still transfers playback back to `Radiobox`

#### Scenario: An app pause blocks the resume

- **GIVEN** Spotify is playing
- **AND** librespot reports `paused` with no orchestrator pause in the preceding correlation window
- **WHEN** the orchestrator receives `restarted`
- **THEN** no transfer is issued
- **AND** it logs `spotify.autoresume=skipped_guard`

#### Scenario: An app pause 3 minutes before the restart blocks the resume

- **GIVEN** librespot reported a user `paused` 3 minutes before the signal
- **WHEN** the orchestrator receives `restarted`
- **THEN** no transfer is issued and it logs `spotify.autoresume=skipped_guard`

#### Scenario: Playback that left playing more than 2 minutes ago is not resumed

- **GIVEN** playback left `playing` more than 2 minutes before the signal (by the orchestrator's own pause) and never returned to `playing`
- **WHEN** the orchestrator receives `restarted`
- **THEN** no transfer or device lookup is issued

#### Scenario: A killed librespot that never reported stopping is resumed

- **GIVEN** Spotify was playing and librespot was killed without emitting any `paused`/`stopped` event
- **WHEN** the orchestrator receives `restarted`
- **THEN** it transfers playback back to `Radiobox` with `play:true`

#### Scenario: A restart during a voice turn waits for the turn

- **GIVEN** Spotify is playing and a listen window is open
- **WHEN** the orchestrator receives `restarted`
- **THEN** no transfer is issued while the window is open
- **AND** once the window closes with playback still owed, the transfer is issued

#### Scenario: A wake during the device wait holds the transfer

- **GIVEN** Spotify is playing and the orchestrator received `restarted`
- **AND** a wake opens a listen window while it waits for `Radiobox` to relist
- **WHEN** `Radiobox` relists while the window is still open
- **THEN** no transfer is issued while the window is open
- **AND** once the window closes with playback still owed, the transfer is issued

#### Scenario: A failed voice stop still blocks the resume

- **GIVEN** Spotify is playing and the user says "stop"
- **AND** the Spotify pause call fails against the drifted device
- **WHEN** the orchestrator receives `restarted`
- **THEN** no transfer is issued and it logs `spotify.autoresume=skipped_guard`

#### Scenario: The device never relists

- **GIVEN** Spotify is playing
- **WHEN** the orchestrator receives `restarted`
- **AND** `Radiobox` is not listed within the poll budget
- **THEN** no transfer is issued
- **AND** the playback state is cleared to stopped, so the next wake neither pauses nor resumes Spotify
- **AND** exactly one WARN is logged with `spotify.autoresume=device_timeout`

#### Scenario: A user action during the device wait survives the give-up

- **GIVEN** Spotify is playing and the orchestrator received `restarted`
- **AND** while it waits for `Radiobox`, the user starts BBC playback or a wake opens a listen window
- **WHEN** `Radiobox` is not listed within the poll budget
- **THEN** the playback state the user action set is left in place
- **AND** exactly one WARN is logged with `spotify.autoresume=device_timeout`

#### Scenario: The watcher notifies only after a successful restart

- **WHEN** the watcher's restart of `radiobox-librespot` succeeds
- **THEN** it POSTs `{"event":"restarted","cause":"driftwatch"}` to the orchestrator's loopback `/spotify/event`
- **AND** when the restart fails it POSTs nothing
