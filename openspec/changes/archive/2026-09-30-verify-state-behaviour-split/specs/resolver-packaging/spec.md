## MODIFIED Requirements

### Requirement: Verifier covers resolver presence, reachability, and a smoke /resolve

The verify playbook (`make verify-*`) SHALL include probes that assert the following:
- (a) `/etc/containers/systemd/radiobox-resolver.container` is present and Quadlet-sourced;
- (b) `radiobox-resolver.service` is active;
- (c) `/health` on `127.0.0.1:3000` from the guest's root netns returns 200 with the documented shape;
- (d) `POST /resolve { kind: "live_radio", name: "radio4" }` returns HTTP 200 with `tier: "tier2"` and a non-empty `stream_url`.

(a)–(c) are state checks and run in the verification role. (d) runs in `deploy/satellite/verify.sh`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `make verify-vm`
- **THEN** all four resolver probes report PASS

#### Scenario: Verifier fails loudly when the resolver is missing or unreachable

- **WHEN** the resolver Quadlet source is absent, the unit is inactive, or `/resolve` returns a non-2xx
- **THEN** the verifier reports the failing probe and points at `journalctl -u radiobox-resolver.service -n 50` and `podman logs radiobox-resolver`
- **AND** exits non-zero

### Requirement: Verifier covers the playback surface

The verify playbook SHALL include probes that assert the following:
- (a) mpv is present in the resolver image;
- (b) `/dev/snd` is mounted into the resolver container exactly when the host has it;
- (c) `POST /play { kind: "live_radio", name: "radio4" }` returns HTTP 200 with `state: "playing"` and no `stream_url` field;
- (d) `GET /state` is reachable;
- (e) `POST /pause` transitions state to `paused`;
- (f) `POST /stop` transitions state to `idle`.

(a), (b) and (d) are state checks and run in the verification role. (c), (e) and (f) change what is playing, so they run in `deploy/satellite/verify.sh` only when `RADIOBOX_VERIFY_INVASIVE=1`.

#### Scenario: Verifier passes after a successful provision

- **WHEN** the canonical deployment automation completes against the dev VM
- **AND** the operator runs `make verify-vm-full`
- **THEN** all six playback probes report PASS

#### Scenario: Verifier fails when mpv is missing from the image

- **WHEN** the resolver image was built without mpv (regression)
- **AND** the operator runs `make verify-vm`
- **THEN** the check asserting `podman exec radiobox-resolver command -v mpv` fails

#### Scenario: Verifier fails when /play returns a stream_url

- **WHEN** a regression causes `/play` to expose `stream_url` in its response body
- **AND** the operator runs `make verify-vm-full`
- **THEN** the verifier's `/play` probe fails on the no-`stream_url` assertion
- **AND** the failure message names the regression
