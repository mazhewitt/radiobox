# VM verification probes misreport when the environment, not the code, is wrong

Status: done (implemented 2026-09-20; live proof on the next `make test-all` run)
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

## Comments

- 2026-09-20 (scratch-loop, opus-implementer + critic): **done.** Shared helpers
  in `deploy/lib/remote.sh`: `guest_answers`/`require_guest_answers <host> <port>`
  (python3 `gethostbyname` + `nc -z -w 3`; rc 2 unresolvable, 1 no answer, with
  the decision's exact messages) and `asr_reachable <url>` (guest-side nc via
  `run_remote_root`; rc 0/1, rc **2** for an empty/unparseable URL) +
  `remote_asr_url`. Defect 1: `deploy/test-all.sh` VM stage preflights
  `require_guest_answers "$vm_host" 8080` before any probe; verify.sh Probes I
  and Z3 run a positive control (orchestrator :8080 on `$VM_HOST`) and report
  `probe_fail "… skipped — no positive control …"` when it is missing — a FAIL,
  never a green skip. Defect 2: verify.sh ZW6 uses `asr_reachable` (skip text
  byte-identical); all FOUR /listen-driving e2e scripts (not just the one
  named) gain the `skip: ASR unreachable at <url> — run 'make asr-server-dev'`
  guard. Critic blocker fixed: ASR is mandatory on every host, so an EMPTY URL
  only ever means ssh to the guest failed — it now returns rc 2 and the e2e
  scripts skip with "could not read RADIOBOX_ASR_URL from the guest … is <host>
  up and deployed?" instead of falling through and misreporting as a missing
  fixture (verify.sh keeps its pre-existing "proceed on empty" behaviour; rc 1
  alone skips). Tests: `deploy/_lib/tests/test_env_failure_preflight.py` (15,
  behavioural — the real helpers with `nc` stubbed as EXPORTED FUNCTIONS, RED
  first, Probe I mutation RED; 0.2 s). Live: `require_guest_answers radiobox-vm
  8080` → 0; `:1` → does-not-answer; `no-such-host.invalid` → does-not-resolve;
  guest-side `asr_reachable http://192.168.158.1:8645` → 0.
  **Gate caveat:** the full deploy-lib discover ran 254 tests with 19
  failures, ALL in `test_whatsapp_pair` / `test_whatsapp_paired_check` /
  `test_librespot_driftwatch` — every one a subprocess timeout or its
  consequence, because this laptop is currently stalling 20–75 s on the FIRST
  exec of any freshly written executable in a temp dir (Gatekeeper-style
  assessment; 1.9 s inside the repo tree, instant when run via `bash file`).
  Those tests build fresh PATH stubs per case; none touch this change (memory
  `test-local-deploy-lib-timeouts` already lists them as the flaky set).
  Noted, not done: the pre-existing "fixture missing on guest" skip also
  conflates ssh failure with an absent file; standalone e2e runs (outside
  `make test-all`) have no `require_guest_answers` positive control; verify.sh
  keeps its generic `read_remote_env_value` rather than `remote_asr_url`.
