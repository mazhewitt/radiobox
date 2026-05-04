## ADDED Requirements

### Requirement: Wakeword service exposes runtime health indicators
The wakeword service SHALL expose a loopback-only `GET /health` endpoint that reports its current runtime readiness without requiring a wake event. The endpoint SHALL return HTTP 200 when the service process is running, even when one or more dependencies are degraded. The response SHALL include at least `running`, `enabled`, `input_mode`, `model`, `confidence`, `capture_ms`, `capture_device`, `capture_device_visible`, `playback_device_visible`, `orchestrator`, and `last_check` fields. The nested `orchestrator` object SHALL include at least `reachable` and `base_url`. The payload MAY include an optional `reason` field for degraded states.

#### Scenario: ALSA mode reports healthy local readiness
- **WHEN** `radiobox-wakeword.service` is active
- **AND** `RADIOBOX_WAKE_ENABLED=true`
- **AND** the service is running in `alsa` mode with visible capture and playback devices
- **AND** the orchestrator health surface is reachable at the configured base URL
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `enabled=true`
- **AND** the response includes `input_mode="alsa"`
- **AND** the response includes `capture_device_visible=true`
- **AND** the response includes `playback_device_visible=true`
- **AND** the response includes `orchestrator.reachable=true`

#### Scenario: Disabled mode reports disabled without failing the endpoint
- **WHEN** `radiobox-wakeword.service` is active
- **AND** `RADIOBOX_WAKE_ENABLED=false`
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `enabled=false`
- **AND** the response includes `running=true`
- **AND** the response does not require a capture device to be visible

#### Scenario: Fixture mode on a null-audio host remains observable
- **WHEN** `radiobox-wakeword.service` is active
- **AND** the service is running with `RADIOBOX_WAKE_INPUT=fixture`
- **AND** the host exposes no capture or playback ALSA device
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `input_mode="fixture"`
- **AND** the response includes `capture_device_visible=false`
- **AND** the response includes `playback_device_visible=false`
- **AND** the response still exposes the configured orchestrator base URL

#### Scenario: Orchestrator unreachable is reported as degradation, not process failure
- **WHEN** `radiobox-wakeword.service` is active
- **AND** the configured orchestrator URL is unreachable
- **THEN** `GET /health` returns HTTP 200
- **AND** the response includes `orchestrator.reachable=false`
- **AND** the response includes `running=true`
- **AND** the response includes an explanatory `reason` or equivalent degraded diagnostic

### Requirement: Wakeword health endpoint is loopback-only
The wakeword health endpoint SHALL bind only to root-netns loopback on the target host and SHALL NOT be exposed on the LAN.

#### Scenario: Wakeword health is reachable locally but not from the LAN
- **WHEN** `radiobox-wakeword.service` is active
- **THEN** `GET http://127.0.0.1:<wakeword-health-port>/health` succeeds on the target host
- **AND** the same endpoint is not reachable from another host on the LAN