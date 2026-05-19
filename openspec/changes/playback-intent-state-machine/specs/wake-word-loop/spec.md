## ADDED Requirements

### Requirement: Satellite signals orchestrator when listen window ends without dispatch

Whenever the satellite has POSTed `/listening/start` for a wake event AND the wake-loop decision tree concludes without dispatching `/listen` for that window, the satellite SHALL POST `/listening/cancel` to the orchestrator. This SHALL apply on both no-dispatch paths:

- **First-window no-speech bail without preroll-rescue**: the first VAD window terminates with `speech_seen=false`, the preroll-rescue gate does not fire (insufficient voiced speech in the preroll, or playback was active suppressing it), AND the late-boop path is the only remaining branch — but no second-window dispatch will occur until after the second window completes. The cancel covers the case where the late-boop second window also no-speeches.

  In practice the satellite SHALL POST `/listening/cancel` when the **after-boop** second window also bails on no-speech (i.e. the `wake.no_speech_after_boop` event), since this is the terminal "we gave up" branch for this wake event.

- **Preroll-only first-window bail**: when running with the late-boop disabled (fixture mode, missing boop asset) and the preroll-rescue gate does not fire, the satellite SHALL POST `/listening/cancel` immediately on the first-window no-speech event.

The POST SHALL be fire-and-forget with a short timeout (e.g. 500 ms). On failure (orchestrator unreachable, timeout, non-2xx response), the satellite SHALL log a WARN diagnostic and continue the wake loop — the orchestrator's watchdog backstop covers this case.

The cancel POST SHALL include the `listen_token` returned by the matching `/listening/start` response, when available, so the orchestrator can match the cancel to its listen-window state.

When the wake-loop decision tree DOES dispatch `/listen` (first-window speech, preroll-rescue, or second-window speech), the satellite SHALL NOT POST `/listening/cancel` — the orchestrator's `/listen` handler is the end-of-listen signal for those branches.

#### Scenario: After-boop no-speech POSTs /listening/cancel

- **WHEN** OpenWakeWord fires at time T in `alsa` mode and the user says only "hey jarvis"
- **AND** the first-window VAD bails on no-speech
- **AND** the preroll-rescue does not apply
- **AND** the late-boop fires and the second window also bails on no-speech
- **AND** the satellite logs `wake.no_speech_after_boop` per the existing late-boop requirement
- **THEN** the satellite POSTs `/listening/cancel` to the orchestrator (fire-and-forget, ≤500 ms timeout)
- **AND** includes the `listen_token` from the matching `/listening/start` response if one was captured
- **AND** returns to the wake-listening state regardless of cancel outcome

#### Scenario: First-window no-speech POSTs cancel when late-boop is suppressed

- **WHEN** the first-window VAD bails on no-speech
- **AND** the preroll-rescue gate does NOT fire
- **AND** the late-boop is suppressed (fixture mode OR missing boop asset)
- **THEN** the satellite POSTs `/listening/cancel` immediately on the first-window bail
- **AND** does NOT open a second window
- **AND** returns to the wake-listening state

#### Scenario: Cancel POST failure is logged and ignored

- **WHEN** the satellite POSTs `/listening/cancel`
- **AND** the orchestrator is unreachable, times out, or returns a non-2xx response
- **THEN** the satellite logs a WARN diagnostic (`listening_cancel_failed`)
- **AND** the satellite returns to the wake-listening state without retrying
- **AND** the orchestrator's listen watchdog backstop will eventually release the listen window

#### Scenario: Preroll-rescue dispatch does NOT trigger /listening/cancel

- **WHEN** the first-window VAD bails on no-speech
- **AND** the preroll-rescue gate fires (preroll holds substantial speech AND nothing was playing)
- **AND** the satellite dispatches the preroll-only WAV to `/listen`
- **THEN** the satellite SHALL NOT POST `/listening/cancel`
- **AND** the orchestrator's `/listen` handler is the end-of-listen signal for this wake event

#### Scenario: Successful second-window dispatch does NOT trigger /listening/cancel

- **WHEN** the late-boop fires after a first-window bail
- **AND** the second VAD window captures speech and dispatches `/listen`
- **THEN** the satellite SHALL NOT POST `/listening/cancel`
- **AND** the orchestrator's `/listen` handler is the end-of-listen signal for this wake event
