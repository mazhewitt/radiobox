## ADDED Requirements

### Requirement: A persistently unreachable speaker is surfaced on orchestrator health

The orchestrator SHALL count consecutive failed EQ applies against the speaker and reset the count on a successful apply. Applies that are skipped — EQ disabled, or the active zone does not use the speaker — are not attempts and SHALL NOT change the count. When the count reaches a configurable threshold (`RADIOBOX_A10_UNREACHABLE_PLAYS`, default 3, minimum 1) the orchestrator SHALL log exactly one warning naming the count, SHALL stay quiet (debug level) for further failures until a success resets the count, and SHALL log one informational line when a marked outage ends. The per-attempt warning required by "EQ switching is best-effort and never affects playback" is unchanged and additional.

The orchestrator `GET /health` response SHALL carry an `a10` block with `reachable` (false once the threshold is reached), `consecutive_failures`, `last_ok_at` (RFC3339 of the last successful apply, null if none since boot) and `last_error` (the most recent failure reason, null after a success). Before any attempt since boot the block SHALL read `reachable: true` with `consecutive_failures: 0` — unknown is not unreachable. The block SHALL NOT change the overall health status or the HTTP status code: the speaker is a best-effort device.

#### Scenario: Three consecutive failures mark the speaker unreachable with one warning

- **WHEN** the speaker's control endpoint fails on three consecutive plays
- **THEN** `/health.a10.reachable` is `false`, `consecutive_failures` is 3 and `last_error` names the failure
- **AND** exactly one "A10 unreachable for 3 consecutive plays" warning was logged
- **AND** a fourth failure logs no further warning
- **AND** `/health` still returns HTTP 200 with its overall status unchanged

#### Scenario: A successful apply resets the signal

- **WHEN** the speaker answers `EQOn` and `EQLoad` on the next play after being marked unreachable
- **THEN** `/health.a10.reachable` is `true`, `consecutive_failures` is 0, `last_ok_at` is set and `last_error` is null
- **AND** one informational "reachable again" line is logged

#### Scenario: A skipped apply is not evidence

- **WHEN** the active zone is the living room (the speaker is silent) or EQ is disabled
- **THEN** no command is sent to the speaker and `consecutive_failures` is unchanged

#### Scenario: Before the first attempt the speaker reads as reachable

- **WHEN** `/health` is requested before any EQ apply since boot
- **THEN** `a10` reads `reachable: true, consecutive_failures: 0, last_ok_at: null, last_error: null`
