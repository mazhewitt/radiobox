## ADDED Requirements

### Requirement: Laptop dev VM playback is audible without a host-audio relay
The canonical macOS laptop development path SHALL support audible VM-side playback from the laptop speaker when the orchestrator uses the `vm` playback target. The VM SHALL expose a guest-local audio backend to the playback process running inside the guest, and the path SHALL NOT depend on a TCP-forwarded audio server, a host-local mpv process, or any other host-side playback shim. The same guest-local audio backend SHALL be consumable by the `bbc`-resident playback process or container used for UK-routed playback, so Tier 3 exclusives can be exercised in the laptop dev environment without leaving the target topology.

#### Scenario: VM playback is audible on the laptop speaker
- **WHEN** an operator runs `radiobox play radio4` with `RADIOBOX_PLAYBACK_TARGET=vm` against the canonical Lima-managed laptop guest
- **THEN** the VM-side playback process starts successfully
- **AND** audible output is produced on the laptop speaker via the guest-local audio backend
- **AND** no TCP audio tunnel or separate host-local playback process is required

#### Scenario: BBC-routed playback uses the same guest-local audio backend
- **WHEN** the laptop dev environment plays content that must be consumed from the `bbc` network namespace
- **THEN** the playback process or container inside `bbc` uses the same guest-local audio backend as other VM-side playback
- **AND** audible output is produced on the laptop speaker without bypassing the `bbc` namespace

#### Scenario: Verification fails loudly when the guest audio backend is missing
- **WHEN** provisioning or verification runs against the canonical Lima-managed laptop guest
- **AND** the guest has no usable local audio backend for VM-side playback
- **THEN** the verification step exits non-zero
- **AND** the failure message names the missing guest audio prerequisite
- **AND** the workflow does not silently fall back to a TCP audio relay