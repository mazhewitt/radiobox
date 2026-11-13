# Dev-VM PipeWire engine stops draining playback after hours up — Z7 and ZW6 go red for an environment reason

Status: ready-for-human (code landed 2026-11-13, units 1 and 2 on main; outstanding: VM stall drill `podman pause radiobox-pipewire` then `make test-vm` expecting HEALED, and `make test-all` on the Studio) — was: ready-for-agent (unit 1 landed 2026-11-13; remaining: unit 2 VM-only self-heal in deploy/test-all.sh, plus the human stall drill) — was: ready-for-agent (re-queued 2026-11-13, Maz approved the re-run — **decisions A + B unchanged; the silent WAV is built with `printf` + `head` from `/dev/zero`, no Python and no image change; the test stub runs the real payload**; read "## Re-queued 2026-11-13" before the Refined section) — was: ready-for-human (escalated 2026-11-12, scratch-loop: two attempts failed) — was: ready-for-agent (refined 2026-11-11, Maz — **A + B: silent `pw-play` pre-probe in verify.sh that names "engine stall" and captures diagnostics first + VM-only self-heal; no sink-exercising quadlet healthcheck**; see "## Refined 2026-11-11") — was: needs-info — one occurrence; reproduce or catch the next one with the engine's logs BEFORE restarting (they were empty of anything but `flatpak check failed` noise this time). If it recurs, the fix candidates are (a) a `verify.sh` pre-probe that runs `timeout 5 pw-play <silent wav>` from the piper container and names "engine stall" instead of letting Z7/ZW6 fail as code, and/or (b) a healthcheck on `radiobox-pipewire` that exercises a sink, not just the socket.
Reported: 2026-09-20
Reporter: Claude (scratch-loop batch gate)

## What happened

`make test-all` on radiobox-vm failed Z7 (Piper `/speak` → 500
`playback_timeout`: "pw-play playback did not finish within 5.6s") and ZW6
(fixture wakeword round-trip never reached resolver `playing`). Everything else
passed. `radiobox-pipewire` had been Up 11 h (healthy); piper/resolver/wakeword
had just been recreated by `make deploy-vm`.

Proof it was the engine, not the new images: inside the piper container a
0.5 s **silent** WAV also stalled (`timeout 10 pw-play /tmp/t.wav` → exit 124);
`pw-cli ls Node` showed `kitchen`/`living_room` sinks present; the engine log
had only `mod.access flatpak check failed` + `detected old client version 4`
warnings. `systemctl restart radiobox-pipewire` (then piper/resolver/wakeword)
→ `/speak` 200 in 0.84 s. No code changed in between.

## Why it matters

The batch that was being gated (resolver span fixes, zone-state mount, an
orchestrator test, lockfiles) had nothing to do with audio; a red Z7 reads as
"Piper broke" and costs a diagnosis each time. The archived
`vm-piper-speak-hang` bounded the child so this surfaces as a typed 500 instead
of a hang — good — but the probe still cannot say *engine stall*.

## Not yet known

- Whether the wedge is time-based (11 h), triggered by client churn (many
  container recreations attach/detach streams), or the Fusion HD-Audio device
  underneath stalling. The `detected old client version 4` lines are from
  pw-play/mpv in trixie vs the engine — noted, probably unrelated.

## Comments

### 2026-11-13 scratch-loop (opus-implementer + adversarial-critic): unit 2 landed

Unit 2 of .scratch/vm-test-suite-gaps/03 is done. The VM stage of test-all.sh now heals a stalled PipeWire engine, but only on the dev VM. Unit 1 was already on main (5f0d42f6), so the "return blocked" condition did not apply.

What changed:
- `heal_pipewire_engine_stall <host>` in deploy/lib/vm_selfheal.sh runs unit 1's real `pipewire_silent_play_rc` and `pipewire_stall_capture` via `selfheal_run_root`. rc 0: nothing. rc 124/137: capture diagnostics first; on a non-dev-VM host fail red with the named cause and restart nothing; on the dev VM restart radiobox-pipewire, piper, resolver, wakeword in order and re-probe once (healed: `HEALED` warning plus `selfheal_record pipewire-stall`; still stalled or no result: red). No result or other rc: red, never restart.
- deploy/test-all.sh sources pipewire_stall.sh, calls the heal in `run_vm()` after the fixture-env heal and before verify.yml and the capture mute (a pipewire restart recreates kitchen_mic), and registers the new test in `run_local`. verify.sh/verify.yml untouched.
- OpenSpec delta openspec/changes/pipewire-engine-stall-preprobe/specs/test-harness/spec.md (ADDED requirement); task 2.1 ticked. openspec/specs/ untouched.

Tests: scripts/tests/test_vm_selfheal_pipewire_stall.sh, 17 decision-table checks plus 3 wiring checks, stubbing only `selfheal_run_root`. Mutation: all 10 mutants red. test_pipewire_stall_probe.sh still 34/34; shellcheck clean. Gate: `make test-local` exit 0.

Still to do (human): VM drill (`podman pause radiobox-pipewire`, `make test-vm`, expect HEALED and a line in /var/lib/radiobox/pipewire-stall-heals.log) and `make test-all` on the Studio. Nothing deployed, no ansible run.

### 2026-11-13 scratch-loop (opus-implementer + adversarial-critic): unit 1 landed

Unit 1 of vm-test-suite-gaps/03 is done: the silent PipeWire engine-stall pre-probe (PW0), in `deploy/lib/pipewire_stall.sh` and `deploy/satellite/verify.sh`. This run fixed all four retry findings.

1. Transport rc check was untested. A `255marker` transport case prints `pwprobe rc=0` then exits 255; dropping `rc == 0 &&` now turns the test red.
2. Plain verify-pi plays a stream, which the spec forbade. Added OpenSpec change `openspec/changes/pipewire-engine-stall-preprobe/` (proposal, tasks, MODIFIED pi-deployment delta): one bounded silent PW0 `pw-play` in a bare run, plus the diagnostics write under `/var/lib/radiobox/diag` on a stall. `openspec validate` passes.
3. Z7/ZW6 skip was tested on a stand-in. The shell test now extracts the real `run_piper_speak_probe` and `run_wakeword_fixture_probe` from verify.sh with awk and runs them. Moving either skip below its call goes red. `test_verify_invasive_flag.py` stubs `pipewire_stall_skip` and asserts no `command not found`.
4. No host-side time limit. Host runs `timeout -k 2 15 podman exec radiobox-piper ...`, the container runs `timeout -k 2 5 pw-play`; 137 counts as a stall like 124. Tests: `HANG_EXEC`, `PLAY_RC=137`.

Tests added: `scripts/tests/test_pipewire_stall_probe.sh` (34 checks: dash-executed payload with a well-formed WAV, both timeout bounds with -k, host exec expiry, pw-dump expiry, 137 kill, transport 255/empty/255marker, manifest gate, real Z7/ZW6 wrappers skip on stall, bare-run behaviour, capture-before-fail ordering).

Mutation sweep, 11 mutations inside the diff, all red: dropped rc check; `return 1` to `true` on transport; dropped host bound, `-k` fallback, pw-dump `timeout 15`; manifest check replaced with `true`; dropped pw-cli capture or whole capture; removed 137 case; reintroduced bash-only `$'...'`; removed either Z7/ZW6 skip or moved it below its call.

Proof against the real image (dev VM, over ssh): the exact probe command returned `pwprobe rc=0`. The container `/bin/sh` is dash, `timeout` is GNU coreutils 8.32 (`-k` supported), no temp WAV left in `/tmp`. Nothing changed on the VM.

Gate: `make test-local` EXIT=0. Afterwards only shellcheck-disable comments were added; focused test still 34/34, shellcheck clean.

Critic findings rebutted: none; all four were real and fixed. The ssh transport (`run_remote_root`) is still unbounded as for every verify.sh probe, but the new podman exec has a host-side bound so a hung exec reads as a stall.

Still owed (human): the stall drill (`podman pause radiobox-pipewire`, then `make verify-vm`). Remaining: unit 2, the VM-only self-heal in `deploy/test-all.sh`.

### 2026-11-12 scratch-loop escalation (two attempts failed, changes reverted)

Attempt 1: critic blockers/majors.
- Inert test: transport-failure branch (probe returns no result, PW0 'transport failure') had no test; mutating pipewire_silent_play_rc `|| return 1` to `|| true` stayed green.
- Blocker: silent-WAV generator mis-quoted for dash. `printf %q` of the multi-line Python emits a bash-only `$'...'` literal; the container's /bin/sh (dash) cannot parse it, so the probe returns rc=3 on every host (PW0 "failed (rc=3)" on every verify; a real wedge returns 3 not 124, so ENGINE_STALL stays 0 and the heal never fires). Fix idea: make the inner script dash-safe (single line with `;`, bash -c, stdin), or drop in-container Python (ship a silent WAV in tts/Containerfile, or printf + head /dev/zero). Prove against the real piper image.
- Major: the podman stub returned PLAY_RC for any `sh -c` payload without running it, so quoting/python3/dash defects were invisible (29 checks green while the probe was rc=3 everywhere). Stub should execute the payload via /bin/sh and stub only pw-play/timeout; mutation of a reintroduced `$'...'` quote must be caught.

Attempt 2: done, but mutation testing found inert tests.
- `_pipewire_engine_present` verify_manifest_has_unit branch: replacing `verify_manifest_has_unit radiobox-pipewire` with `true` stayed green (33 pass); the harness never defines that function so the branch is dead.
- Hung pw-dump: removing `timeout 15` from the pw-dump capture stayed green because the test stubs timeout as a passthrough.
Each test must be rewritten to observe its defect.

### 2026-11-12 scratch-loop escalation (later attempt blocked, no changes to revert)

Implementer returned blocked: the task says unit 1 is available to build on, but it is not on main. Unit 2 (the VM-only self-heal) cannot call or re-run a probe that does not exist, and the interface for passing a stall result to test-all.sh has not been chosen. Needs a human to land unit 1 first (or merge units 1 and 2) and to pick the stall-result interface. The working tree was clean (`jj diff --stat` empty), so nothing was restored.

## Re-queued 2026-11-13 (Maz approved; the detail below is Claude's sharper spec)

Maz's decisions A and B in the Refined section stand. This section narrows *how*, from what the
two failed attempts showed (see Comments). Where it differs from the Refined section, this wins.

### Unit 1 — what must be different this time

- **Silent WAV: no Python, no image change.** Build the ~0.3 s WAV inside `radiobox-piper` with
  POSIX `sh` only: a 44-byte RIFF header from `printf` with octal escapes, then `head -c` from
  `/dev/zero`. The container's `/bin/sh` is dash: no `$'...'`, no `printf %q` of a multi-line
  string, no `\x` escapes in `printf`.
- **Prove it against the real image.** Run the exact inner script once on the dev VM
  (`podman exec radiobox-piper sh -c <inner>`; it is silent and changes nothing) and record the
  exit code and `pw-play` result in Comments. If the VM is unreachable, say the proof is owed.
- **The podman stub runs the payload.** For `exec radiobox-piper sh -c <payload>` the test stub
  executes the payload through `/bin/sh` (use `dash` when it is installed). Only `pw-play` and
  `timeout` are stubbed, as exported functions. The healthy case asserts rc 0 and that `pw-play`
  was handed a readable, well-formed WAV.
- **Every branch has a test that fails when the branch is broken.** The earlier attempts left
  three inert:
  - the transport-failure branch (the probe returns no result);
  - the manifest check in `_pipewire_engine_present`: define `verify_manifest_has_unit` in the
    harness so both outcomes are exercised, or remove the branch if it is not needed;
  - the `timeout` on the `pw-dump` capture: the `timeout` stub must be able to simulate expiry,
    so that removing the bound turns a test red. A passthrough stub cannot see it.

### Unit 2 — the stall-result interface

- Do **not** pass a result out of `verify.sh` or `verify.yml`. `deploy/test-all.sh`'s VM stage
  calls the unit 1 probe function from the shared lib **itself**, before `verify`, the same way
  the `02` and `/tmp` heals run (`deploy/lib/vm_selfheal.sh`: `is_dev_vm_host`,
  `selfheal_run_root`, `selfheal_record`). On a stall it captures diagnostics, heals, re-probes,
  and either continues or goes red with the named cause.
- `verify.sh` keeps its own pre-probe from unit 1 for the Pi and for `verify` run alone. There it
  only names the failure; it never restarts anything.
- Unit 2 runs only if unit 1 is on main. If it is not, return blocked.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz)

- **A: add a pre-probe that names the cause and captures the evidence first.**
- **B: add a VM-only self-heal** after the capture, the same pattern as `02`. The heal is counted
  and loud.
- **Rejected: (b), a healthcheck that exercises a sink.** The quadlet template
  `deploy/ansible/roles/quadlet_install/templates/radiobox-pipewire.container.j2` is shared with the
  Pi, so prod would play a stream every 15 s with `HealthOnFailure=kill`. That's too much risk for
  a one-off VM event.

### Facts checked 2026-11-11

- No recurrence has been recorded. The VM's `radiobox-pipewire` has been up 5 days and is healthy.
- The healthcheck is `pw-cli info 0` (template :64-68; 15 s interval, 2 retries, kill). It
  stayed green through the 2026-09-20 wedge.
- Z7 is at `deploy/satellite/verify.sh:428-438`. It is invasive-only; it speaks aloud. ZW6 is
  the fixture wakeword round trip. Nothing in the repo says "engine stall".

### Unit 1 — engine-stall pre-probe with diagnostics capture (A)

1. In `verify.sh`, before Z7 and ZW6, add a probe that runs `timeout 5 pw-play <silent wav>`
   inside `radiobox-piper`.
   - Use a ~0.3 s silent WAV that ships in the image or is generated in the container on the
     fly. Don't depend on the host's `/tmp`; see `dev-vm-tmp-perms-regress-on-boot/01`.
   - It is silent, so it runs in **non-invasive mode too**, Pi included.
2. **On a stall (exit 124):**
   - **First** capture, without restarting anything:
     - `pw-cli ls Node`;
     - `pw-dump` (or `pw-top -b -n 2` if `pw-dump` is too large);
     - the last ~300 lines of the `radiobox-pipewire` journal/podman logs;
     - container uptimes (`podman ps`).

     Write them to a timestamped file in a stable location: on the VM,
     `/var/lib/radiobox/diag/pipewire-stall-<ts>.txt`. Print the path.
   - **Then** fail once with `✗ PipeWire engine stall (environment, not code) — diagnostics: <path>`.
   - Skip Z7 and ZW6 with `skipped — engine stall`. They must not add two code-looking reds.
3. Tests: a shell test with stubbed `podman` (exported bash functions, not temp executables;
   memory `macos-fresh-exec-stall-breaks-stub-tests`):
   - a stall triggers capture, then the named failure, then Z7/ZW6 skipped, in that order;
   - a healthy probe changes nothing;
   - capture runs **before** any restart (a stub records the call order).
   - Mutation check: dropping the capture step reds the test.

### Unit 2 — VM-only self-heal (B)

1. In `deploy/test-all.sh`'s VM stage (not in `verify.sh` itself, which also serves the Pi),
   handle an engine-stall result from the pre-probe as follows:
   1. restart `radiobox-pipewire`, then `radiobox-piper`, `radiobox-resolver` and
      `radiobox-wakeword`;
   2. re-run the pre-probe;
   3. on success, print `⚠ HEALED: PipeWire engine stall — restarted (diagnostics: <path>)`,
      append a timestamped line to `/var/lib/radiobox/pipewire-stall-heals.log`, and continue the
      run;
   4. if it still stalls, go red with the named cause.
2. Gate it on the VM provider/host, sharing the gate helper with `02` unit 2 if that has landed.
   On the Pi it only fails, with the named cause; it never restarts.
3. Tests: the decision table (VM + stall → heal, then continue; VM + stall twice → red; Pi + stall
   → named fail, no restart; no stall → no-op), with stubs.

### Acceptance

- `make test-all` on the Studio is green.
- Drill on the VM: `podman pause radiobox-pipewire`, which wedges it the same way: the socket
  stays, nothing drains. If pausing doesn't reproduce the `pw-play` stall, use `SIGSTOP` on the
  engine process (memory `fusion-vm-as-pi-systemd-proxy`: SIGSTOP, not SIGKILL). Then:
  - run `verify` alone: one named `engine stall` failure plus a diagnostics file; Z7 and ZW6 are
    skipped, not red;
  - run `make test-vm`: `⚠ HEALED`, a heal-log line, and a green run.

  Unpause or SIGCONT afterwards if the heal didn't do it.
- The diagnostics file from the next real occurrence goes in this issue's Comments. That
  answers "Not yet known".
