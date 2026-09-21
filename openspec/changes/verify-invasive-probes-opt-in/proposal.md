## Why

`make verify-pi` was not a read-only check: Probe J force-restarted
`radiobox-gluetun` (taking bbc-netns, chromium, the resolver and both relays
with it) and Probe ZW6 rewrote `wakeword.env` into fixture mode and restarted
the wakeword service — on 2026-09-04 that overlapped an XVF3800
re-enumeration and produced ~37k PortAudio xrun lines on prod. Operators
need a "are services up" check they can run against a live household without
knocking it over (`.scratch/verify-pi-invasive-probes/01`, decided
2026-09-21).

## What Changes

- **Gate** Probes J/K/L (forced Gluetun restart + recovery) and ZW6 (fixture
  wake round-trip) behind `RADIOBOX_VERIFY_INVASIVE=1`. Without it they report
  `PASS … skipped — invasive probes disabled`.
- **Add** `make verify-pi-full` / `verify-vm-full` (`-e verify_invasive=true`)
  as the invasive tier; the verification role derives the env var from that
  playbook var (default off). Bare `verify-pi` / `verify-vm` are read-only.
- **Keep** the invasive tier on every automated recovery proof: the VM e2e
  gate (`deploy/test-all.sh`) and `deploy/fusion/deploy.sh`'s post-deploy /
  explicit verify runs set it.
- `update.yml` / `bootstrap.yml` are untouched — they never ran the
  verification role.

## Capabilities

### Modified Capabilities

- `pi-deployment` — the operator-workflow requirement's audio-loop scenario
  now names the two tiers: the wake-fixture round-trip is proven by
  `verify-pi-full` (and every deploy-time / VM-gate run), not by a bare
  `verify-pi`.
