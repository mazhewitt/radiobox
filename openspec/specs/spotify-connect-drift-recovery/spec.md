# spotify-connect-drift-recovery Specification

## Purpose
TBD - created by archiving change librespot-drift-auto-recovery. Update Purpose after archive.

## Requirements

### Requirement: Drifted librespot sessions are detected and recovered proactively on the host

The Pi SHALL run a host-side watcher that follows the `radiobox-librespot` journal and detects Connect-session drift in each of its observed presentations. On detection, the watcher SHALL restart the `radiobox-librespot` unit, subject to a cooldown so repeated detections (e.g. during a Spotify-side outage) cannot restart the unit in a tight loop; the unit's existing restart-storm guard remains the backstop. The watcher SHALL NOT restart the unit on healthy playback traffic. Because librespot is an upstream image, detection SHALL NOT depend on any in-container probe, endpoint, or file.

Drift does not present one way, so the watcher SHALL recognise all of:

- a **rapid re-authentication loop** — at least N re-`Authenticated` events within a W-second window, co-occurring with dealer channel-closed errors;
- **key starvation** — a session drop mid-load followed by an audio-key request timing out on the dead channel, which decodes the track to silence while the orchestrator still reports success;
- a **stranded session** — the session closing with no re-authentication within a configurable threshold.

Detection SHALL NOT depend solely on journal content. A stranded librespot emits no log lines at all, so the watcher SHALL maintain an independent clock (a periodic tick in its own input) that lets an *absence* of expected activity trigger detection. Thresholds SHALL be configurable.

#### Scenario: Wedged reconnect loop is recovered before a user turn

- **GIVEN** librespot has drifted and its journal shows the reconnect-loop signature (repeated re-`Authenticated` + dealer channel-closed within the window)
- **WHEN** the watcher observes the signature
- **THEN** it restarts `radiobox-librespot` (outside the cooldown)
- **AND** librespot establishes a fresh Connect session and `Radiobox` serves the next play normally

#### Scenario: A stranded session is recovered before a user turn

- **GIVEN** librespot has logged that its connection to the server closed
- **AND** it has neither re-authenticated nor logged anything further
- **WHEN** the stranded threshold elapses
- **THEN** the watcher restarts `radiobox-librespot` (outside the cooldown)
- **AND** `Radiobox` is back in the kitchen account's device list before the next user turn

#### Scenario: A session that recovers on its own is left alone

- **GIVEN** librespot has logged that its connection to the server closed
- **WHEN** it re-authenticates before the stranded threshold elapses
- **THEN** the watcher takes no action

#### Scenario: Healthy playback does not trigger a restart

- **WHEN** librespot logs ordinary track-load and session traffic matching no signature
- **THEN** the watcher takes no action

#### Scenario: Cooldown bounds restart frequency

- **WHEN** a drift signature is detected again within the cooldown window after a watcher-initiated restart
- **THEN** the watcher does not restart the unit again until the cooldown elapses

#### Scenario: A deploy that changes the watcher makes the change live

The watcher is a long-running process that reads its detection logic and
thresholds once, at startup. Writing new files to the host is therefore not
enough to change its behaviour — a deploy did exactly that on 2026-07-31 and
left a three-day-old process running superseded detection logic while the
receiver kept failing.

- **WHEN** a deploy changes the watcher's script or its threshold configuration
- **THEN** the deploy restarts the watcher
- **AND** the running process is using the deployed logic and thresholds

#### Scenario: A watcher that loses its input stream does not linger

- **WHEN** the watcher's journal stream ends for any reason
- **THEN** the watcher exits rather than staying active with nothing observed
- **AND** the service manager restarts it

### Requirement: A transfer failure against a listed device recovers by restart-and-retry within the turn

When a user-initiated `play_spotify` transfer fails with a 5xx while `Radiobox` IS present in the kitchen account's device list (the listed-but-drifted presentation), the orchestrator SHALL treat it as session drift: signal the restart-only host trigger (no credential restore), wait for the restart to complete and `Radiobox` to be listed — using restart-completion evidence, not device presence alone — within a bounded window, and retry the play exactly once. If recovery does not complete within the window, the orchestrator SHALL speak the existing unreachable error as the terminal fallback. Background ducking `pause`/`unpause` calls SHALL NOT trigger this recovery; they remain log-and-continue.

#### Scenario: Listed-but-drifted device recovers within the turn

- **WHEN** the user utters "play X on Spotify"
- **AND** `Radiobox` is listed but the transfer returns HTTP 500
- **THEN** the orchestrator signals the restart-only host trigger
- **AND** waits for restart completion plus device presence within the window
- **AND** retries the play once, which succeeds on the fresh session
- **AND** no error is spoken

#### Scenario: Recovery window expires

- **WHEN** a user-initiated play hits a transfer 500 against a listed device
- **AND** the restart does not complete (or the device does not return) within the window
- **THEN** the orchestrator speaks the existing unreachable error
- **AND** issues no further retries this turn

#### Scenario: Ducking calls do not trigger drift recovery

- **WHEN** a listening-start `pause` (audio duck) call fails with a transfer error
- **THEN** the orchestrator logs and continues without signalling any restart trigger

### Requirement: Host restarts of librespot record a completion stamp observable by the orchestrator

Every host-side unit that restarts `radiobox-librespot` on the orchestrator's behalf (reclaim, force-stop/drift restart) SHALL, after `systemctl restart` returns, record a completion stamp in the shared trigger location. The stamp SHALL carry a timestamp such that the orchestrator can distinguish a restart completed after its signal from any earlier restart.

#### Scenario: Stamp is written after the restart completes

- **WHEN** a host trigger unit restarts `radiobox-librespot`
- **THEN** a completion stamp with a current timestamp exists in the shared location once the restart has finished
- **AND** the stamp's timestamp is later than the orchestrator's signal time for that recovery

### Requirement: An autonomous driftwatch restart resumes in-progress Spotify playback

After the host watcher successfully restarts `radiobox-librespot`, it SHALL notify the orchestrator by POSTing `{"event":"restarted","cause":"driftwatch"}` to the orchestrator's loopback `POST /spotify/event`, fire-and-forget with a 5 s client timeout. It SHALL NOT notify after a failed restart.

The orchestrator SHALL record every Spotify pause it issues itself (the listen-window pause, voice pause/stop). A librespot `paused` or `stopped` event that does not arrive within a short correlation window after one of the orchestrator's own pauses, and does not arrive inside an auto-resume confirmation window (below), SHALL count as a user pause. Every `paused`/`stopped` event SHALL record the time playback left `playing`. A later `playing` event SHALL clear that time and any user pause. These events SHALL NOT change the end-of-listen resume: the orchestrator's own wake-window pause never counts as a user pause.

On a `restarted` event the orchestrator SHALL resume only when all of these hold:
- Spotify was the current provider;
- playback was playing, or had left playing no more than 2 minutes before the signal;
- no user pause (app event, voice pause, or voice stop) occurred since playback was last playing. A voice pause or stop counts even when its Spotify call failed (for example against the drifted device).

A librespot that was killed without emitting any event still counts as playing. There is no time-of-day restriction.

To resume, the orchestrator SHALL wait (within the reclaim poll budget) for `Radiobox` to be listed in the kitchen account's device list, then transfer playback with `PUT /v1/me/player {device_ids:[<id>], play:true}`, relying on Spotify's server-side context and position.

An accepted transfer (2xx, or a 403 "Restriction violated") only means Spotify took the request; the resume SHALL count as `ok` only once librespot reports `playing`. The orchestrator SHALL wait a bounded confirmation window (default 5 s) for a `playing` event that arrived at or after the moment the transfer was issued. If none arrives, it SHALL re-apply the conditions and, if they still hold, issue exactly one resume retry (`PUT /v1/me/player/play?device_id=<id>`, no body, keeping Spotify's context and position) and wait again; the retry's HTTP result SHALL NOT decide the outcome, only a `playing` event does. A `paused`/`stopped` event between the transfer and the end of confirmation is the resume's own echo (for example librespot restoring the track paused) and SHALL NOT count as a user pause; a genuine app pause inside that window is attributed to the resume as well, and the retry may play over it. If a listen window opens during confirmation, the orchestrator SHALL stop attributing events to the resume, wait for the window to close, re-apply the conditions to the state the turn left, and confirm afresh; it SHALL NOT issue the retry while the window is open, and a `playing` from the end-of-listen resume confirms the auto-resume. The orchestrator SHALL log the transfer's HTTP status, the retry's result, and the name of every librespot player event it receives.

If a listen window is open when the event arrives, or opens while the orchestrator waits for the device, the orchestrator SHALL NOT transfer while it is open; it SHALL wait for it to close and apply the conditions to the state the turn left. If the device does not relist in time, the transfer fails, or no `playing` arrives after the retry, the orchestrator SHALL give up and log one WARN. Giving up SHALL clear its playback state to stopped (no current provider to pause or resume) only if Spotify is still the current provider and the playback state is unchanged since the conditions were checked; a user action in the meantime SHALL be left in place. Every outcome SHALL be logged with a `spotify.autoresume` marker (`ok`, `skipped_guard`, `device_timeout`, `transfer_failed`, `not_playing`).

#### Scenario: Restart while playing resumes once the device is listed

- **GIVEN** Spotify is the current provider and playing
- **WHEN** the orchestrator receives `restarted`
- **AND** `Radiobox` is listed in the device list
- **THEN** the orchestrator issues `PUT /v1/me/player` with `{"device_ids":["<id>"],"play":true}`
- **AND** once librespot reports `playing`, logs `spotify.autoresume=ok` with no resume retry

#### Scenario: A `playing` that beats the transfer's response confirms the resume

- **GIVEN** the orchestrator has issued the transfer
- **WHEN** librespot reports `playing` before Spotify's response to the transfer returns
- **THEN** the resume is confirmed and logged `spotify.autoresume=ok`
- **AND** no resume retry is issued

#### Scenario: A transfer restored paused is retried once and confirmed

- **GIVEN** the transfer is accepted
- **AND** librespot reports `paused` instead of `playing`
- **WHEN** the confirmation window passes without `playing`
- **THEN** that `paused` does not count as a user pause
- **AND** exactly one `PUT /v1/me/player/play?device_id=<id>` is issued
- **AND** when librespot then reports `playing`, it logs `spotify.autoresume=ok`

#### Scenario: An accepted transfer that never plays gives up

- **GIVEN** the transfer is accepted (2xx or a 403 "Restriction violated")
- **WHEN** no `playing` arrives after the transfer or after the one retry
- **THEN** the playback state is cleared to stopped (compare-and-set as for `device_timeout`)
- **AND** exactly one WARN is logged with `spotify.autoresume=not_playing`

#### Scenario: A voice turn during confirmation owns the device

- **GIVEN** the transfer is accepted and the orchestrator is waiting for `playing`
- **AND** a wake opens a listen window
- **THEN** no resume retry is issued while the window is open
- **AND** if the user says "stop" in that turn, the resume is skipped as soon as the window closes and no retry is issued
- **AND** if the turn ends with the end-of-listen resume, librespot's `playing` confirms the auto-resume with no retry on top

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
