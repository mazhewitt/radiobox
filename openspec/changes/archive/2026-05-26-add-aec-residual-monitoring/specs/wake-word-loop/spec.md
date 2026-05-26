## ADDED Requirements

### Requirement: AEC residual energy is observable on hardware-AEC hosts

When the wakeword service is configured for a host with on-chip acoustic echo cancellation (`RADIOBOX_WAKE_HARDWARE_AEC=true`), the service SHALL open the ALSA capture device in stereo so the AEC residual channel exposed by the device's production mux is preserved, SHALL feed the AEC-cleaned (left) channel to OpenWakeWord without any change to detection behaviour, and SHALL emit the residual (right) channel energy to journald as a structured metric line at a fixed cadence so an operator can observe AEC effectiveness across playback volumes without running a separate measurement session.

The detection pipeline, the dispatch contract, and the per-frame iterator API consumed by `run_loop` SHALL remain unchanged. The metric is observability-only — it MUST NOT alter capture timing, wake confidence handling, dispatch, or any other behaviour defined elsewhere in this specification.

#### Scenario: Residual RMS is logged continuously during normal operation on a hardware-AEC host

- **WHEN** the wakeword service is started with `RADIOBOX_WAKE_HARDWARE_AEC=true` on a host whose capture device exposes the XVF3800 production mux (L=AEC'd, R=residual)
- **THEN** the service opens the capture device in stereo
- **AND** OpenWakeWord receives the L channel as before (no change to wake confidence or detection latency)
- **AND** journald receives a structured `aec.residual rms_db=<value>` line approximately every 10 seconds
- **AND** the reported `rms_db` value is the dBFS of the rolling R-channel RMS over that window, bounded at a documented floor when the channel is digitally silent

#### Scenario: Non-AEC host keeps mono capture unchanged

- **WHEN** the wakeword service is started with `RADIOBOX_WAKE_HARDWARE_AEC` unset or false (UTM, Lima, fixture mode, or any deployment without on-chip AEC)
- **THEN** the service opens the capture device in mono exactly as it does today
- **AND** no `aec.residual` metric line is emitted
- **AND** the existing wake detection, dispatch, and fixture-mode behaviour are byte-for-byte unchanged

#### Scenario: Residual logging does not perturb wake detection

- **WHEN** a wake word is captured on a hardware-AEC host while residual logging is active
- **THEN** the detection succeeds with the same confidence it would have produced under mono capture for the same L-channel signal
- **AND** the captured utterance window is dispatched to `/listen` under the existing dispatch contract with no additional fields, no additional retries, and no timing change attributable to residual logging
