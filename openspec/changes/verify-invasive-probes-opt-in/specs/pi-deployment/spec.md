## MODIFIED Requirements

### Requirement: Operator workflow on the Pi parallels the UTM workflow

The system SHALL provide `make deploy-pi`, `make update-pi`, `make verify-pi`, and `make test-pi-connection` Makefile targets that operate on the Pi exactly the way `make deploy-utm` operates on the UTM. Each Pi target SHALL be a one-line wrapper around `ansible-playbook ... --limit pi`. `make verify-pi` SHALL be a read-only health check: it SHALL exit non-zero if the Pi-specific audio loop, idempotency, or post-reboot health checks fail, and it SHALL NOT restart any Radiobox service. The probes that prove recovery by forcing a restart (the Gluetun restart and its netns/CDP/orphan-container recovery checks, and the fixture-mode wake round-trip that rewrites `wakeword.env` and restarts the wakeword service) SHALL run only when `RADIOBOX_VERIFY_INVASIVE=1` is set, which `make verify-pi-full` / `make verify-vm-full` (`-e verify_invasive=true`), the post-deploy verify run and the VM e2e gate do; a bare run SHALL report each of those probes as a pass marked skipped, naming the flag.

#### Scenario: deploy-pi is idempotent

- **WHEN** `make deploy-pi` is run twice in succession with no source changes
- **THEN** the second run's PLAY RECAP shows `changed=0`
- **AND** the running container identities (creation timestamps) are unchanged

#### Scenario: test-pi-connection succeeds without sudo

- **WHEN** `make test-pi-connection` is run and the Pi is reachable
- **THEN** the check exits 0 within 10 seconds without prompting for a password

#### Scenario: verify-pi covers the audio loop end-to-end

- **WHEN** `make verify-pi` runs against a Pi with USB audio attached
- **THEN** the playbook asserts `arecord -l` inside the wakeword container lists the USB device
- **AND** asserts the `audio` GID is present in `podman inspect radiobox-wakeword`
- **AND** issues a `POST /speak` to piper and asserts a 2xx response with no ALSA slave errors in the journal
- **AND** no Radiobox service is restarted: the Gluetun-restart probes and the fixture wake round-trip report `PASS … skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)`
- **AND** the playbook exits 0 only if every non-skipped assertion passes

#### Scenario: verify-pi-full proves recovery end-to-end

- **WHEN** `make verify-pi-full` (or the post-deploy verify run, or the VM e2e gate) runs
- **THEN** every assertion of the read-only run is made
- **AND** `radiobox-gluetun` is force-restarted and the bbc netns rebinds, CDP recovers and exactly one Chromium container remains
- **AND** a wake-detection fixture is exercised and the orchestrator records a span entry through to `voice.intent`
- **AND** the playbook exits 0 only if all assertions pass

#### Scenario: Containers come back healthy after Pi reboot

- **WHEN** the Pi is rebooted and the boot completes
- **THEN** within 90 seconds, `systemctl is-active radiobox-gluetun radiobox-resolver radiobox-bbc-chromium radiobox-orchestrator radiobox-piper radiobox-wakeword` reports `active` for all six
- **AND** `make verify-pi` from the laptop subsequently exits 0
