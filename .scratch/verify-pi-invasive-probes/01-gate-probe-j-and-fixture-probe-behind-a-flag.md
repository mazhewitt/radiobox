# `make verify-pi` still restarts prod units — gate Probe J and the fixture wake probe behind an opt-in flag?

Status: ready-for-agent — decided 2026-09-21 (Maz): opt-in flag `RADIOBOX_VERIFY_INVASIVE=1` gates BOTH Probe J and the fixture wake probe; `make update-pi` / `deploy-pi` (the verification role invoked from the deploy playbooks) set it so a deploy still proves recovery; a bare `make verify-pi` / `verify-vm` is read-only and reports both probes as `PASS … skipped — invasive probes disabled (set RADIOBOX_VERIFY_INVASIVE=1)`. Test surface: deploy-lib text/behavioural tests over verify.sh (precedent `test_env_failure_preflight.py`) + the Ansible role passing the env var from update.yml/bootstrap.yml (text test). Keep every other probe unchanged. (hoisted 2026-09-20 from `archive/verify-pi-wipes-onbox-journal/01` at archive time — the journal vacuum is fixed, this residual is the remaining invasiveness)
Reported: 2026-09-04
Reporter: agent

## What

`deploy/satellite/verify.sh` is not read-only on prod even after the journal
fix: Probe J force-restarts gluetun (and with it bbc-netns, chromium, resolver
and both relays), and the fixture wake probe restarts wakeword in fixture mode
(observed 2026-09-04 overlapping an XVF3800 re-enumeration → ~37k PortAudio
xrun lines). The Makefile help now says INVASIVE.

## Decision needed

Gate both behind a flag that `make verify-pi` does NOT set by default (so
"verify" is a read-only health check on prod) and set it only for `verify-vm`
and post-deploy runs — versus keeping them on because they are what proves a
deploy actually works. This changes what `verify-pi` proves after a deploy, so
it is a human call. Until then use `podman ps` + `:8080/health` + Loki for
"are services up" (memory `verify-pi-is-invasive`).
