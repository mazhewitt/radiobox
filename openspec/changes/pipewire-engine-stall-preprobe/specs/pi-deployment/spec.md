# pi-deployment spec delta: silent PipeWire engine-liveness pre-probe in verify

## MODIFIED Requirements

### Requirement: Operator workflow on the Pi parallels the UTM workflow

The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`. `make verify-pi` SHALL be a read-only health check. It SHALL exit non-zero if the Pi-specific audio loop, idempotency, or post-reboot health checks fail. It SHALL NOT restart any Radiobox service, start, pause, stop or duck playback, speak audio, or write mixer state. One silent exception is allowed: the engine-liveness pre-probe (PW0) plays about 0.3 s of generated silence through `pw-play` inside `radiobox-piper`, bounded by `timeout` at both the container and host level, before the Piper `/speak` and wake round-trip probes. It is inaudible and does not touch playback, ducking or the mixer. If the bound expires (an engine stall), PW0 captures read-only diagnostics to `/var/lib/radiobox/diag/pipewire-stall-<ts>.txt` (the only file a bare run may write), restarts nothing, fails once with `✗ PipeWire engine stall (environment, not code) — diagnostics: <path>`, and the Piper `/speak` and wake round-trip probes report `PASS … skipped — engine stall` instead of failing on the same cause.

The following probes have side effects and SHALL run only when `RADIOBOX_VERIFY_INVASIVE=1` is set:
- the Gluetun restart and its netns/CDP/orphan-container recovery checks;
- the fixture-mode wake round-trip that rewrites `wakeword.env` and restarts the wakeword service;
- the resolver `/play` smoke and the pause/stop transition;
- the orchestrator `POST /listening/start` pause envelope;
- the Piper `/speak` smoke;
- the XVF synthetic re-add event that restarts `radiobox-pipewire`;
- the XVF decoy PCM write and its restore.

`make verify-pi-full` / `make verify-vm-full` (`-e verify_invasive=true`), the post-deploy verify run and the VM e2e gate set the flag. A bare run SHALL report each of those probes as a pass marked skipped, naming the flag.

The state checks SHALL run natively in the verification role before `verify.sh`'s behaviour probes. These are unit activity, health endpoint shapes, rendered env and Quadlet files, container network and device config, netns topology, and the XVF install and firmware rate. Ports and the XVF USB id SHALL come from the same group_vars the verify manifest is rendered from. The PipeWire engine and AirPlay sidecar checks SHALL apply only under `pipewire_enabled`. The wakeword unit SHALL be required to be active only when `RADIOBOX_WAKE_ENABLED=true`.

#### Scenario: deploy-pi is idempotent

- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo

- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password

#### Scenario: verify-pi covers the audio loop end-to-end

- **WHEN** `make verify-pi` runs against a Pi with USB audio attached
- **THEN** the playbook asserts the wakeword container sees its configured capture device
- **AND** asserts the `audio` GID is present in `podman inspect radiobox-wakeword`
- **AND** asserts Piper `/health` is ready, with no ALSA slave errors in the journal
- **AND** no Radiobox service is restarted, and nothing audible plays, speaks, ducks or writes the mixer: the invasive probes report `PASS … skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)`
- **AND** the only stream opened is PW0's bounded, silent `pw-play` engine-liveness probe
- **AND** the playbook exits 0 only if every non-skipped assertion passes

#### Scenario: verify-pi-full proves recovery end-to-end

- **WHEN** `make verify-pi-full` (or the post-deploy verify run, or the VM e2e gate) runs
- **THEN** every assertion of the read-only run is made
- **AND** `radiobox-gluetun` is force-restarted and the bbc netns rebinds, CDP recovers and exactly one Chromium container remains
- **AND** `/play` starts playback, and pause then stop return the resolver to idle
- **AND** `POST /listening/start` returns the pause envelope
- **AND** a `POST /speak` to piper returns a 2xx response
- **AND** on an XVF host, a synthetic re-add event restarts the PipeWire engine and restores the PCM baseline from a decoy level
- **AND** a wake-detection fixture is exercised and the orchestrator records a span entry through to `voice.intent`
- **AND** the playbook exits 0 only if all assertions pass

#### Scenario: Containers come back healthy after Pi reboot
- **WHEN** the Pi is rebooted and the boot completes
- **THEN** within 90 seconds, `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword` reports `active` for all six
- **AND** `make verify-pi` from the laptop subsequently exits 0

#### Scenario: A wedged PipeWire engine is one named failure, not three
- **WHEN** `make verify-pi` (or `make verify-vm`, bare or full) runs while the PipeWire engine is wedged (its `pw-cli info 0` healthcheck still green)
- **THEN** PW0's silent `pw-play` hits its bound and PW0 first writes `pw-cli ls Node`, `pw-dump`, the last 300 lines of the `radiobox-pipewire` journal and podman logs, and `podman ps` to `/var/lib/radiobox/diag/pipewire-stall-<ts>.txt`, every capture command itself bounded
- **AND** nothing is restarted
- **AND** the run reports exactly one failure for it: `✗ PipeWire engine stall (environment, not code) — diagnostics: <path>`
- **AND** in a full run the Piper `/speak` and wake round-trip probes report `PASS … skipped — engine stall`
- **AND** a probe that returns no result (ssh or podman transport failure) is a distinct named failure, never read as healthy or as a stall
