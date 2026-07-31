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

