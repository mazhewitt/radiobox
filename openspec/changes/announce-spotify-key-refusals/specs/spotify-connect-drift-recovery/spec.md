## ADDED Requirements

### Requirement: Spotify refusing audio keys is announced in the kitchen

The host watcher SHALL count tracks for which librespot could not load the audio key. When a configurable number of tracks in a row (default 3) are refused, with no track loading in between and no gap longer than a configurable limit (default 120 s), it SHALL POST `{"event":"keys_refused","cause":"driftwatch"}` to the orchestrator's loopback `POST /spotify/event`, with a 5 s client timeout. While the same run of refusals continues it SHALL report again at a configurable interval (default 600 s). It SHALL NOT restart `radiobox-librespot` because of refusals, and SHALL NOT report refusals more than 60 s old that it reads while replaying the journal at startup.

On `keys_refused` the orchestrator SHALL say that Spotify is refusing to play. It SHALL do so whatever its recorded playback state, because librespot sends no `playing` event for a refused track. The announcement SHALL be treated as unprompted speech over silence: it requests the speaker warm-up even when the recorded state is playing. If a listen window is open, the orchestrator SHALL wait for it to close, and SHALL stay quiet if that turn stopped playback or moved it away from Spotify, or if the window stays open too long.

#### Scenario: Every track is refused

- **GIVEN** Spotify is refusing librespot the audio keys
- **WHEN** a third track in a row is refused
- **THEN** the kitchen hears that Spotify is refusing to play
- **AND** librespot is not restarted

#### Scenario: One track is refused among tracks that load

- **WHEN** a single track is refused and the next one loads
- **THEN** nothing is announced

#### Scenario: A long outage

- **WHEN** refusals continue without a pause for longer than the repeat interval
- **THEN** the announcement is repeated once per interval, not once per track

#### Scenario: Spotify was started from the phone app

- **GIVEN** the orchestrator's recorded state is stopped
- **WHEN** Spotify is started from the app and its tracks are refused
- **THEN** the announcement is still made

#### Scenario: Somebody is talking to Radiobox

- **GIVEN** a listen window is open when `keys_refused` arrives
- **WHEN** the turn ends having stopped Spotify or started the radio
- **THEN** nothing is announced
- **AND** if the turn left Spotify playing, the announcement follows it

#### Scenario: The watcher restarts during a deploy

- **WHEN** a restarted watcher replays refusals more than 60 s old
- **THEN** it does not report them
