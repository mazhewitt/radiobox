## ADDED Requirements

### Requirement: Provisioning script creates the `bbc` network namespace with `wg0` as its only route
The provisioning script (`deploy/satellite/setup.sh`) SHALL leave the host with a `bbc` network namespace that contains a loopback interface and a WireGuard `wg0` interface as its default route, and no other network interfaces.

#### Scenario: Fresh Ubuntu ARM host is provisioned end-to-end
- **WHEN** `deploy/satellite/setup.sh` is run as root on a fresh Ubuntu ARM host with a valid WireGuard peer config supplied at the expected path
- **THEN** `ip netns list` on the host includes `bbc`
- **AND** `ip netns exec bbc ip link show` lists only `lo` and `wg0`
- **AND** `ip netns exec bbc ip route show default` reports a default route via `wg0`
- **AND** the script exits with status 0

#### Scenario: Missing WireGuard peer config aborts early
- **WHEN** `deploy/satellite/setup.sh` is run without a valid WireGuard peer config at the expected path
- **THEN** the script exits non-zero before creating the `bbc` namespace or mutating routes
- **AND** the error message names the expected config path and points at the template under `deploy/satellite/`

### Requirement: Root namespace keeps its LAN default route unchanged
The provisioning script SHALL NOT modify the root netns default route, its LAN interface, or its existing VPN configuration (NordVPN CLI state on the dev VM).

#### Scenario: Root netns egress is unchanged after provisioning
- **WHEN** `deploy/satellite/setup.sh` has run successfully on a host whose root netns previously egressed via the existing LAN/VPN interface
- **THEN** `ip route show default` in the root netns still points at the pre-existing interface
- **AND** existing vm-service behaviour and LAN reachability (SSH, mDNS) continue to work unchanged

### Requirement: Egress inside `bbc` is UK-routed
The `bbc` namespace SHALL egress through the WireGuard tunnel to a UK exit for IP-geolocated requests.

#### Scenario: Geolocated probe from `bbc` returns a UK IP
- **WHEN** `ip netns exec bbc curl -s --max-time 10 https://ifconfig.me/country_code` is run
- **THEN** the response body is `GB`

#### Scenario: Geolocated probe from root netns returns the home/LAN-exit country
- **WHEN** `curl -s --max-time 10 https://ifconfig.me/country_code` is run in the root netns
- **THEN** the response body is the operator's LAN-exit country (not necessarily `GB`)

### Requirement: `bbc` namespace has no LAN reachability
The `bbc` namespace SHALL have no route to the host's LAN; attempts to reach LAN addresses from inside `bbc` SHALL fail.

#### Scenario: LAN address is unreachable from `bbc`
- **WHEN** `ip netns exec bbc curl -sI --max-time 5 http://<host-lan-ip>` is run, where `<host-lan-ip>` is any address on the VM's LAN (gateway, another device)
- **THEN** the command fails (exit code non-zero; no HTTP response)

### Requirement: Provisioning is idempotent
The provisioning script SHALL be safe to re-run. Re-running on an already-provisioned host SHALL NOT mutate netns or interface state and SHALL exit 0.

#### Scenario: Second run on an already-provisioned host is a no-op
- **WHEN** `deploy/satellite/setup.sh` is run a second time on a host where a previous run completed successfully
- **THEN** the script exits with status 0
- **AND** `ip netns list` still includes `bbc` with the same interfaces as before
- **AND** the script logs indicate each mutating step was skipped ("already present")

#### Scenario: Partial prior state is detected and completed
- **WHEN** `deploy/satellite/setup.sh` is run on a host where the `bbc` namespace exists but `wg0` has not been moved into it
- **THEN** the script completes the remaining steps (moves `wg0` into `bbc`, adds the default route)
- **AND** final state satisfies all other requirements in this capability

### Requirement: Validation probes are runnable standalone
The provisioning workflow SHALL expose a validation entry point (`deploy/satellite/verify.sh` or equivalent) that exercises the UK-egress, home-egress, no-LAN, and idempotency invariants and exits non-zero on any failure.

#### Scenario: Verify script passes on a correctly provisioned host
- **WHEN** `deploy/satellite/verify.sh` is run on a host that has been provisioned successfully
- **THEN** it reports each probe (UK egress from `bbc`, home egress from root, LAN unreachable from `bbc`) as passing
- **AND** it exits with status 0

#### Scenario: Verify script fails loudly when the `bbc` namespace is missing
- **WHEN** `deploy/satellite/verify.sh` is run on a host where the `bbc` namespace does not exist
- **THEN** it reports the missing namespace as the first failure
- **AND** it exits with a non-zero status
