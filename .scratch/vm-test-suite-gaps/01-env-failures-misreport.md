# VM verification probes misreport when the environment, not the code, is wrong

Status: ready-for-agent
Reported: 2026-08-08
Reporter: claude (found while gating the degraded-mode change on the Fusion VM)

## What

Two independent defects in the VM stage of `make test-all`. Both were hit in a
single run, and both cost time by pointing at the code under test when the
actual cause was the dev environment.

## Defect 1 — negative probes pass vacuously when the guest hostname is stale

`make test-all` addresses the guest as `VM_HOST` (default `radiobox-vm`, resolved
via the laptop's `/etc/hosts`). When the VM's DHCP lease moves and that entry
goes stale, the probes split into two groups:

- **Positive** probes fail loudly and correctly. `Probe T` (orchestrator
  `/health` at `http://radiobox-vm:8080/health`) failed exactly as it should.
- **Negative** probes pass for the wrong reason. `Probe I` ("CDP is not exposed
  on the guest LAN address") and `Probe Z3` ("Piper /health is loopback-only and
  not exposed on radiobox-vm:8091") assert that a port is *unreachable*. An
  unresolvable hostname makes them pass without testing anything.

Observed 2026-08-08: the VM moved to `192.168.158.129` while `/etc/hosts` still
pinned `192.168.158.130`. `Probe T` failed; `I` and `Z3` reported green.

This is the dangerous half. A stale entry converts the suite's *security*
assertions — "this port is not exposed on the LAN" — into no-ops, while the
failure it does produce points at the orchestrator and invites the reader to go
debug a service that is perfectly healthy.

**Fix**: before running the probes, assert `VM_HOST` resolves AND that the guest
answers on it (any known-open port). Fail with "VM_HOST=<x> does not resolve /
does not answer — the guest may have changed IP" rather than letting individual
probes interpret it. A negative probe MUST NOT be allowed to pass unless a
positive control against the same host:port pair has already succeeded.

## Defect 2 — the wake-word fixture e2e has no ASR guard, unlike its sibling

The `/listen` path is ASR-mandatory (post `remove-voice-intent-audio-path`).
Two places drive the wake-word fixture round trip and they disagree:

- `deploy/satellite/verify.sh:934-948` (`wakeword_fixture_roundtrip_probe`)
  checks `RADIOBOX_ASR_URL` with `nc -z` first and returns 3 → reported as
  `PASS Probe ZW6: skipped — RADIOBOX_ASR_URL is unreachable from this host`.
- `deploy/satellite/tests/wakeword-fixture-e2e.sh` has **no such check**. It
  runs the same round trip, never sees a dispatch, and fails the whole of
  `make test-all` with no diagnostic beyond the last `→` echo.

So the identical environmental condition is a graceful skip in one file and a
bare `make: *** [test-all] Error 1` in the other. The failure output does not
mention ASR at all, so nothing points at the real cause (the laptop's
`make asr-server-dev` not running).

**Fix**: lift the `nc -z` ASR reachability check out of `verify.sh` into
`deploy/lib/remote.sh` and call it from both. In the standalone script, follow
the file's own established convention (lines 27-30, 50-53) and `exit 0` with
`skip: ASR unreachable at <url> — run 'make asr-server-dev' on the laptop`.

Note the script already skips for a missing fixture and an unconfigured target,
so skipping is clearly the intended behaviour for "environment not ready" — ASR
was simply missed when it became mandatory.

## Why this matters beyond the inconvenience

`make test-all` is the documented gate in CLAUDE.md ("before calling a change
done"). Anything that makes it red for environmental reasons trains the reader
to discount it, and anything that makes it green without testing (defect 1) is
worse. Both defects push in the direction of the suite meaning less than it
appears to.

## Where it lives

- `deploy/satellite/verify.sh` — probes I, T, Z3; `wakeword_fixture_roundtrip_probe:934`
- `deploy/satellite/tests/wakeword-fixture-e2e.sh` — missing ASR guard
- `deploy/lib/remote.sh` — natural home for a shared reachability helper
- `Makefile:10` — `test-all`, where a `VM_HOST` preflight belongs

## Related

- `.scratch/bbc-vpn-uk-exit-blocked/03-degraded-mode-global-content.md` — the
  change whose gating surfaced both
