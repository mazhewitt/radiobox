# Tasks: deploy-reliability-and-wake-gap-quick-wins

> XVF3800 PCM-persistence (originally section 2) was **deferred** after hardware
> testing — see `.scratch/xvf3800-pcm-resets-on-usb-enum/` and the deferral note
> in proposal.md / design.md.

## 1. StartLimit guard placement (container-self-healing)

- [x] 1.1 Move both `StartLimitIntervalSec=300s` and `StartLimitBurst=10` from `[Service]` to `[Unit]` in each first-party Quadlet that carries `StartLimit*`, mirroring the already-fixed `radiobox-gluetun`. **Five units have both copies** — edit each in `deploy/satellite/quadlets/<unit>.container` AND `deploy/ansible/roles/quadlet_install/templates/<unit>.container.j2`: `radiobox-resolver`, `radiobox-orchestrator`, `radiobox-piper`, `radiobox-wakeword`, `radiobox-bbc-chromium`. **Three units are j2-only** (no source-of-truth `.container`) — edit only the template: `radiobox-audio-tee`, `radiobox-librespot`, `radiobox-whatsapp`.
- [x] 1.2 Add assertions to the `verification` Ansible role (`deploy/ansible/roles/verification/tasks/main.yml`): for each guarded unit, `systemctl show <unit> -p StartLimitIntervalUSec` equals `300000000`/`5min` AND `StartLimitBurst` equals `10`. Deploy fails on mismatch. (Works even when a unit is not `active` — `systemctl show` reads the static unit file.)
- [x] 1.3 Add a `verification`-role assertion: `grep -q '^HEALTH_RESTART_VPN=off$' /etc/radiobox/gluetun.env` (deferred gluetun-self-heal regression guard).

## 2. Wake-to-command gap (latency-observability)

- [x] 2.1 In `vad_endpointed_capture` (`satellite/src/wakeword.py`), capture the monotonic_ns of the first VAD chunk where `prob >= threshold`; extend the returned tuple with it (was 4-ary: `captured, speech_seen, speech_ms, no_speech_bailed`).
- [x] 2.2 Update the existing call sites that unpack the tuple — `run_loop` plus the four tests in `satellite/tests/test_wakeword_vad.py` — so the suite stays green when the arity changes.
- [x] 2.3 In `run_loop`, compute `wake_to_command_gap_ms = (first_speech_ns - wake_detect_ns) // 1_000_000` and add it to BOTH the `wake.capture` and `wake.capture_after_boop` span attrs. Omit the attribute entirely when no speech was captured.
- [x] 2.4 Unit tests on `vad_endpointed_capture` / `run_loop`: stamp taken at first crossing and gap matches a known offset; attribute absent when no speech; present on `wake.capture_after_boop`.

## 3. Verify

- [x] 3.1 `openspec validate --strict deploy-reliability-and-wake-gap-quick-wins` clean.
- [x] 3.2 `make test-local` green. (Note: `make test-local` does NOT run the satellite pytest suite — fix 2 is covered by `cd satellite && PYTHONPATH=src .venv/bin/python -m pytest tests/test_wakeword_vad.py`, 8 passed.)
- [x] 3.3 `make test-from-scratch-deployment` green (required — fix 1 changes `deploy/ansible/**` + Quadlet units). Disposable Lima bootstrap + `verify.yml`; the StartLimit interval + burst assertions ran and passed for all 8 guarded units.
- [x] 3.4 Deploy to the kitchen Pi (`make deploy-pi` then `make update-pi`) and confirm the live StartLimit/burst + gluetun-flag assertions pass on real hardware; wakeword image rebuilt from the dirty tree (carries fix 2). `verify-pi` recap `failed=0`.
- [x] 3.5 Update `.scratch/` issue statuses: startlimit-misplaced + wake-late-fire-instrument-gap → resolved (this change); xvf3800-pcm-resets → back to ready-for-agent with hardware findings (deferred). Image tags auto-derive from git on the Pi (no manual bump needed).
