## ADDED Requirements

### Requirement: Satellite exposes a fire-and-forget canned-WAV endpoint

The satellite's loopback HTTP server (alongside `GET /health`, `POST /chime/start`, `POST /chime/stop`) SHALL expose `POST /play-canned/<id>`. The endpoint SHALL look up `<id>` against the loaded `sounds/canned/manifest.toml` (the same manifest used by the wake-detect canned ack), dispatch playback of the corresponding WAV to the canned-ack ALSA sink (`sounddevice` backend on the same alias used today by `play_canned_ack`), and return a response immediately without waiting for the WAV to finish.

The endpoint SHALL behave as follows:
- 202 Accepted with `{"id": "<id>", "dispatched": true}` when the id is known and playback was successfully dispatched (background thread spawned).
- 404 Not Found with `{"error": "unknown_canned_id", "id": "<id>"}` when the id is not present in the manifest.
- 503 Service Unavailable with `{"error": "manifest_empty"}` when the manifest is empty or could not be loaded at startup (e.g. baked WAVs missing in the image).
- The request body SHALL be empty; the id SHALL be the URL path segment.

The endpoint SHALL be safe to call concurrently with `/chime/start` and `/chime/stop`. It SHALL NOT interfere with an in-flight chime, and `/chime/stop` SHALL NOT interrupt a canned-WAV play (canned acks are short and fire-and-forget). The canned-WAV ALSA sink and the chime ALSA sink remain independent (per the existing three-sink layout: canned-ack / piper / resolver mpv).

The endpoint SHALL be loopback-only (`127.0.0.1`) like the other satellite endpoints, and SHALL be reachable from the orchestrator container via the existing `RADIOBOX_SATELLITE_URL` configuration.

#### Scenario: Known canned id is dispatched and returns immediately

- **WHEN** the orchestrator POSTs to the satellite's `/play-canned/playing_radio_4`
- **AND** the manifest contains `playing_radio_4 = "Playing Radio 4."`
- **AND** the corresponding `sounds/canned/playing_radio_4.wav` exists in the satellite image
- **THEN** the satellite returns 202 with `{"id": "playing_radio_4", "dispatched": true}` within 50 ms
- **AND** the canned WAV begins playing on the canned-ack ALSA sink in a background thread
- **AND** the satellite remains available to serve further `/play-canned/<id>` and `/chime/*` requests while the WAV is playing

#### Scenario: Unknown canned id returns 404

- **WHEN** the orchestrator POSTs to the satellite's `/play-canned/playing_radio_99`
- **AND** the manifest does not contain `playing_radio_99`
- **THEN** the satellite returns 404 with `{"error": "unknown_canned_id", "id": "playing_radio_99"}`
- **AND** no audio is played
- **AND** no error is logged at WARN or above (404 on canned id is an expected fallback signal)

#### Scenario: Empty manifest returns 503

- **WHEN** the satellite is started against a manifest that fails to load (file missing or empty)
- **AND** the orchestrator POSTs to `/play-canned/<any_id>`
- **THEN** the satellite returns 503 with `{"error": "manifest_empty"}`
- **AND** the satellite logs the manifest-load failure at startup at WARN

#### Scenario: Canned playback runs concurrently with an in-flight chime

- **WHEN** a chime is currently playing via `/chime/start`
- **AND** the orchestrator POSTs to `/play-canned/stopped` to confirm a stop
- **THEN** the satellite returns 202 immediately
- **AND** the canned WAV plays on the canned-ack sink without interrupting the chime on its own sink
- **AND** `/chime/stop` (if subsequently called) interrupts only the chime, not the canned-WAV play
