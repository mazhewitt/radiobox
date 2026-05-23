## ADDED Requirements

### Requirement: Piper-fallback path cancels the satellite's deferred ack

When the orchestrator's `dispatch_confirmation` (and `speak_error`) decides to render a confirmation as Piper-rendered prose — i.e. the canned short-circuit returned `None` (no canned id, satellite 404, satellite 503, or satellite RPC error) and the call is about to fall through to the Piper `tts.speak` path — the orchestrator SHALL issue a best-effort `POST /cancel-ack` to the satellite **before** invoking Piper. The cancel SHALL be fire-and-forget with respect to the Piper request: the Piper call SHALL NOT wait for the cancel response, and a failed or slow cancel SHALL NOT delay or fail the Piper response.

The cancel SHALL be issued from both `dispatch_confirmation` (confirmation prose path) and `speak_error` (error prose path), because both route through Piper and both are vulnerable to colliding with the satellite's deferred speech ack at `T_end + RADIOBOX_ACK_GRACE_MS`.

The cancel call SHALL be omitted on the canned short-circuit success path — the existing `POST /play-canned/<id>` already cancels the deferred ack (per the wake-word-loop capability's "Speech-end tick and deferred speech ack" requirement); a redundant cancel would add no value and would log an extra (harmless but noisy) cancel.

A cancel transport failure (network error, timeout, non-2xx response) SHALL be logged at WARN with event `ack.cancel_failed` and SHALL NOT propagate to the Piper call site. The TTS diagnostic returned by `dispatch_confirmation` / `speak_error` SHALL reflect only the Piper attempt outcome — the cancel's success or failure SHALL NOT be reflected in the TTS diagnostic.

#### Scenario: Piper fallback issues cancel-ack before speaking

- **WHEN** the orchestrator calls `dispatch_confirmation("Mr Green collection is next Saturday, the 30th of May.")`
- **AND** the canned lookup table contains no entry for that text
- **THEN** the orchestrator POSTs `/cancel-ack` to the satellite as a fire-and-forget call
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text without waiting for the cancel response
- **AND** the satellite cancels the pending deferred-ack timer (no ack WAV plays for this turn)
- **AND** the user hears only the Piper-rendered prose (no overlapping `aye_alright` / `right_you_are` / `will_do`)

#### Scenario: Piper fallback after canned 404 issues cancel-ack

- **WHEN** the orchestrator calls `dispatch_confirmation("Playing Radio 4.")`
- **AND** the canned lookup maps it to id `playing_radio_4`
- **AND** the satellite returns 404 (`unknown_canned_id`) — the baked WAV is missing from the satellite image
- **THEN** the orchestrator logs `tts.canned_fallback` per the existing requirement
- **AND** the orchestrator POSTs `/cancel-ack` to the satellite before falling through to Piper
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text

#### Scenario: Successful canned short-circuit does NOT issue cancel-ack

- **WHEN** the orchestrator calls `dispatch_confirmation("Playing Radio 4.")`
- **AND** the satellite `/play-canned/playing_radio_4` endpoint returns 202
- **THEN** the orchestrator does NOT POST `/cancel-ack` (the canned dispatch already cancels the deferred ack on the satellite per the wake-word-loop spec)
- **AND** the call returns with `voice="canned"`

#### Scenario: Error prose path also issues cancel-ack

- **WHEN** the orchestrator calls `speak_error("I didn't catch that.")`
- **THEN** the orchestrator POSTs `/cancel-ack` to the satellite as a fire-and-forget call
- **AND** the orchestrator invokes the Piper `/speak` endpoint with the original text
- **AND** the user hears only the Piper-rendered error prose (no overlapping deferred ack)

#### Scenario: Cancel-ack transport failure does not affect Piper outcome

- **WHEN** the orchestrator is about to fall through to Piper for a dynamic-prose confirmation
- **AND** the `POST /cancel-ack` call fails (network error, timeout, non-2xx)
- **THEN** the orchestrator logs `ack.cancel_failed` at WARN with the underlying error
- **AND** the orchestrator still invokes the Piper `/speak` endpoint with the original text
- **AND** the TTS diagnostic returned to the caller reflects only the Piper attempt (not the cancel failure)
