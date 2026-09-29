## ADDED Requirements

### Requirement: Egress inside `bbc` is judged UK-eligible by BBC
The `bbc` namespace SHALL egress through the tunnel that Gluetun terminates to NordVPN UK. The verifier SHALL judge UK eligibility the way BBC does, from `https://www.bbc.co.uk/userinfo` fetched inside `bbc`: the `X-Ip_is_uk_combined` field of its JSON body SHALL be `yes`, and the `X-Country` field is reported with the result. The root netns egress country is not probed.

#### Scenario: BBC judges the `bbc` egress UK-eligible
- **WHEN** `ip netns exec bbc curl -fsSL --max-time 10 https://www.bbc.co.uk/userinfo` is run
- **THEN** the JSON body carries `"X-Ip_is_uk_combined": "yes"`
- **AND** the verifier reports the `X-Country` value with the pass

#### Scenario: A VPN exit BBC has flagged fails the probe
- **WHEN** the `bbc` namespace egresses through an exit whose `X-Ip_is_uk_combined` field is not `yes`, or `bbc.co.uk/userinfo` is unreachable from `bbc`
- **THEN** the verifier fails the UK-egress probe, naming the field values it saw or the unreachable endpoint
- **AND** it exits with a non-zero status

## MODIFIED Requirements

### Requirement: Validation probes are runnable standalone
The provisioning workflow SHALL expose a validation entry point, the verify playbook (`make verify-vm` / `make verify-pi`). It SHALL exercise the UK egress, no-LAN-from-`bbc`, namespace-presence and Gluetun-kill-switch invariants, and SHALL exit non-zero on any failure.

The namespace-presence and kill-switch invariants are state checks and run in the verification role. The kill-switch counts as on only when both `GLUETUN_FIREWALL=on` and `FIREWALL=on` are set. The UK egress and no-LAN round trips run in `deploy/satellite/verify.sh`.

#### Scenario: Verify script passes on a correctly provisioned host
- **WHEN** the verify playbook is run on a host that has been provisioned successfully
- **THEN** it reports each check (UK egress from `bbc`, LAN unreachable from `bbc`, `bbc` namespace present with its tunnel interface and bound to Gluetun, Gluetun healthy with kill-switch on) as passing
- **AND** it exits with status 0

#### Scenario: Verify script fails loudly when the `bbc` namespace is missing
- **WHEN** the verify playbook is run on a host where the `bbc` namespace does not exist or is not bound to a running Gluetun container
- **THEN** the namespace check fails before any behaviour probe runs
- **AND** it exits with a non-zero status

### Requirement: Network isolation verification script validates Quadlet sources and generated services

The deployment verification SHALL include explicit checks that all three Quadlet source files (Gluetun, Chromium, resolver) exist with their canonical image refs and that their generated services are active, in addition to existing network-isolation assertions.

#### Scenario: verify script checks source and generated unit presence

- **WHEN** the verify playbook runs
- **THEN** it asserts that `/etc/containers/systemd/radiobox-gluetun.container`, `/etc/containers/systemd/radiobox-bbc-chromium.container`, and `/etc/containers/systemd/radiobox-resolver.container` exist with canonical `localhost/<unit>` image refs
- **AND** it asserts `radiobox-gluetun.service`, `radiobox-bbc-chromium.service`, and `radiobox-resolver.service` are active and resolve to Quadlet generator output
- **AND** failures are reported with actionable diagnostics pointing to the missing Quadlet source vs the failed generated service

#### Scenario: verify script still validates isolation guarantees

- **WHEN** verification runs after a successful setup
- **THEN** all existing isolation checks remain in place (e.g., public egress blocked in root but available in bbc via VPN)
- **AND** the playbook exits non-zero if either Quadlet-source checks or isolation checks fail

## REMOVED Requirements

### Requirement: Egress inside `bbc` is UK-routed via the Gluetun-terminated tunnel

**Reason:** Its geolocation probes are gone (⚑2, 11-C). The root-netns country probe (old Probe B, `ifconfig.co` with an `ipinfo.io` fallback) was informational only and never failed a run. The `bbc` UK check has used BBC's own `bbc.co.uk/userinfo` eligibility fields since BBC started flagging VPN exits that geolocate as GB. A generic GB country answer does not show that BBC will serve the stream.
**Migration:** Replaced by "Egress inside `bbc` is judged UK-eligible by BBC". Nothing reads the root-netns country any more, and the `PRIMARY_COUNTRY_ENDPOINT` / `FALLBACK_COUNTRY_ENDPOINT` constants are deleted from `deploy/satellite/verify.sh`.
