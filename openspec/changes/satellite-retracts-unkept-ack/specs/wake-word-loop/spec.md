## ADDED Requirements

### Requirement: Satellite retracts a deferred ack that the turn did not keep

When running in `alsa` input mode, if the satellite's deferred speech ack has started playing for a turn and that turn's `/listen` reply is a silent no-route — `result.state == "no_speech"` with no `result.tts` — that arms no follow-up or re-prompt window, the satellite SHALL wait for the ack to finish (bounded, so a wedged player cannot hold the dispatch thread), then play its `i-didnt-catch-that` cue on the canned-ack sink and log `ack.retracted turn_id=<T>` at INFO. The cue SHALL NOT overlap the ack, and the satellite SHALL NOT stop the ack to play it (the deferred ack still plays to completion). The "ack fired" fact SHALL be tracked per turn_id, so an earlier turn's ack cannot trigger a later turn's retraction. A wake with a newer epoch, whether active when the reply arrives or arriving while the ack is still playing, SHALL cancel the retraction (logged as `ack.retraction_superseded` in the latter case).

If the same kind of reply (silent no-route, no window armed) arrives while this turn's deferred ack is still pending (its grace timer has not fired), the satellite SHALL cancel that pending ack locally — only when the pending ack belongs to this turn_id — so the quiet path for a weak accidental wake stays quiet. This uses no HTTP endpoint; `POST /cancel-ack` is unchanged.

This is a second trigger for the `i-didnt-catch-that` cue alongside the double no-speech-bail give-up branch. In `fixture` input mode neither the retraction nor the local cancel happens, so the cue stays unreachable there by construction. The orchestrator side (including the `RADIOBOX_NO_ROUTE_WAKE_CONFIDENCE` silence gate) is unchanged: the orchestrator still speaks nothing on a low-confidence no-route.

#### Scenario: Ack fired, silent no-route
- **WHEN** the deferred ack fired for turn T in `alsa` mode and T's reply is a silent no-route arming no window
- **THEN** after the ack finishes the satellite plays "I didn't catch that" and logs `ack.retracted turn_id=T`

#### Scenario: Reply lands while the ack is still playing
- **WHEN** T's silent no-route reply arrives ~270 ms into the deferred ack
- **THEN** the "I didn't catch that" cue starts only after the ack has finished playing

#### Scenario: Ack did not fire
- **WHEN** T's reply is a silent no-route but no deferred ack played or was pending for T
- **THEN** the satellite stays silent

#### Scenario: Silent no-route beats the ack grace timer
- **WHEN** T's deferred ack is scheduled but has not fired and T's reply is a silent no-route arming no window
- **THEN** the satellite cancels T's pending ack, so neither the ack nor the cue plays

#### Scenario: Early reply does not cancel another turn's ack
- **WHEN** the pending deferred ack belongs to turn T2 and turn T1's silent no-route reply arrives
- **THEN** T2's ack is not cancelled

#### Scenario: Reply carries speech
- **WHEN** the ack fired for T and T's reply carries `result.tts`
- **THEN** no retraction cue plays

#### Scenario: Reply arms a follow-up or re-prompt
- **WHEN** the ack fired for T and T's reply carries `expecting_followup` or `expecting_reprompt`
- **THEN** no retraction cue plays

#### Scenario: Newer wake supersedes
- **WHEN** the ack fired for T but the satellite's active epoch is newer than T's epoch when the reply arrives, or becomes newer while the ack is still playing
- **THEN** no retraction cue plays

#### Scenario: Previous turn's ack does not leak
- **WHEN** the deferred ack fired for an earlier turn T0 and turn T1's reply is a silent no-route with no ack for T1
- **THEN** no retraction cue plays

#### Scenario: Fixture mode never retracts
- **WHEN** the satellite runs in `fixture` input mode and a fired ack is followed by a silent no-route reply
- **THEN** no retraction cue plays
