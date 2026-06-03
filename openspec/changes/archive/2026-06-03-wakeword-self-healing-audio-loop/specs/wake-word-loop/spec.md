## MODIFIED Requirements

### Requirement: Continuous mic capture with wake-word detection

The wakeword service SHALL run a continuous audio capture loop against a configured ALSA capture device and SHALL evaluate the captured audio in near real-time with an OpenWakeWord model. While running, the service MUST NOT require any other service to be reachable, and SHALL continue listening across transient orchestrator outages. The capture loop SHALL be resilient to a stalled or faulting capture device: it SHALL read frames with a bounded wait rather than blocking indefinitely, SHALL act on a capture overflow/xrun status indication rather than only logging it, and SHALL tear down and reopen the capture stream to recover the device when frames stop arriving — all without exiting the detect loop or requiring a process restart. Repeated reopen attempts SHALL be rate-limited so a permanently-absent device does not busy-loop.

#### Scenario: Service starts and remains in listening state

- **WHEN** `radiobox-wakeword.container` is started with `RADIOBOX_WAKE_ENABLED=true` and a valid capture device
- **THEN** the service initialises OpenWakeWord with the configured model
- **AND** opens the configured ALSA capture device for read
- **AND** enters a continuous detect loop that does not exit on transient errors

#### Scenario: Orchestrator unreachable does not crash the loop

- **WHEN** the wakeword service is running
- **AND** the orchestrator is unreachable on its loopback URL
- **THEN** the service continues capturing and detecting
- **AND** logs the dispatch failure as a diagnostic
- **AND** returns to the listening state without exiting

#### Scenario: Capture stall recovers by reopening the stream

- **WHEN** the wakeword service is running in `alsa` mode
- **AND** the capture device stalls so that no frames arrive within the bounded read wait (or a capture overflow/xrun status is raised)
- **THEN** the service tears down and reopens the capture stream against the same configured device
- **AND** resumes feeding the detect loop without the process exiting or being restarted
- **AND** rate-limits reopen attempts when the device remains unavailable

### Requirement: Wakeword service exposes runtime health indicators

The wakeword service SHALL expose a loopback-only `GET /health` endpoint that reports its current runtime readiness without requiring a wake event. The endpoint SHALL return HTTP 200 when the service process is running AND its audio capture loop is live, even when one or more dependencies are degraded. The endpoint SHALL return HTTP 503 when the audio capture loop has stalled (see audio-loop liveness below); a stalled capture loop is the service failing its core function and is distinct from a degraded dependency. The response SHALL include at least `running`, `enabled`, `input_mode`, `model`, `confidence`, `capture_ms`, `vad_tail_ms`, `vad_no_speech_ms`, `capture_device`, `capture_device_visible`, `playback_device_visible`, `orchestrator`, `last_check`, `audio_loop_alive`, and `audio_loop_last_tick_ms_ago` fields. The nested `orchestrator` object SHALL include at least `reachable` and `base_url`. The payload MAY include an optional `reason` field for degraded states.

The service SHALL maintain an audio-loop liveness signal as a monotonic timestamp updated on the thread that consumes captured frames, on every detect-loop iteration that consumes a chunk. `audio_loop_alive` SHALL be true when the time since the last tick is at or below a freeze threshold (default 30000 ms, approximately 3× the AEC residual heartbeat cadence) and false otherwise. `audio_loop_last_tick_ms_ago` SHALL report the elapsed time since the last tick in milliseconds. Dependency degradations (orchestrator unreachable, disabled mode, fixture mode on null-audio hosts) SHALL continue to return HTTP 200 and SHALL NOT set `audio_loop_alive` false on their own.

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
- **AND** the response includes integer `capture_ms`, `vad_tail_ms`, and `vad_no_speech_ms` fields
- **AND** the response includes `audio_loop_alive=true` and a small `audio_loop_last_tick_ms_ago`

#### Scenario: Stalled audio loop returns HTTP 503

- **WHEN** `radiobox-wakeword.service` is active in `alsa` mode
- **AND** the audio capture loop has not ticked for longer than the freeze threshold (default 30000 ms)
- **THEN** `GET /health` returns HTTP 503
- **AND** the response includes `audio_loop_alive=false`
- **AND** the response includes `audio_loop_last_tick_ms_ago` greater than the freeze threshold
- **AND** the response body remains well-formed JSON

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
- **AND** the response includes `audio_loop_alive=true`
- **AND** the response includes an explanatory `reason` or equivalent degraded diagnostic

## ADDED Requirements

### Requirement: Wakeword container restarts automatically on a stalled audio loop

The wakeword container SHALL be configured to restart itself when its `/health` endpoint reports unhealthy for a sustained interval, without operator intervention. The container's Quadlet unit SHALL define a healthcheck that probes the loopback `/health` endpoint and SHALL cause the container to be restarted after at least two consecutive failing probes. The restart mechanism SHALL be guarded against thrashing so that a persistently-unrecoverable fault (for example, an absent capture device) backs off and surfaces as a failed unit to the runtime health-check command rather than restarting in a tight loop. The configured behaviour SHALL be expressible identically on the Pi and UTM deployment targets using the shared Quadlet template; this capability does not require VPN.

#### Scenario: Sustained unhealthy health triggers a container restart

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the wakeword `/health` endpoint returns HTTP 503 for at least two consecutive healthcheck probes
- **THEN** the wakeword container is restarted by the runtime
- **AND** after restart the audio capture loop resumes and `/health` returns HTTP 200 with `audio_loop_alive=true`

#### Scenario: Healthy service is not restarted

- **WHEN** `radiobox-wakeword.service` is active
- **AND** the wakeword `/health` endpoint returns HTTP 200 on every healthcheck probe
- **THEN** the container is not restarted by the healthcheck

#### Scenario: Persistently unrecoverable fault backs off instead of thrashing

- **WHEN** the wakeword `/health` endpoint remains unhealthy across repeated restarts (for example, the capture device is absent)
- **THEN** the restart mechanism backs off after a bounded burst
- **AND** the unit settles in a failed state observable to the runtime health-check command rather than restarting in a tight loop
