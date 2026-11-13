## Why

A wedged PipeWire engine keeps its `pw-cli info 0` healthcheck green, and
then surfaces in verify as two code-looking reds: Z7 (Piper `/speak`) and
ZW6 (the wake round-trip). The 2026-09-20 incident cost a debugging session
chasing those reds before the engine was found wedged
(`.scratch/vm-test-suite-gaps/03`). Decision A (Maz, 2026-11-11) adds a
silent `pw-play` pre-probe that names the stall, captures diagnostics before
anything restarts, and runs in non-invasive mode too, the Pi included. The
pi-deployment requirement says a bare `make verify-pi` plays nothing and
writes nothing, so it needs this amendment.

## What Changes

- `verify.sh` runs Probe PW0 before Z7 and ZW6, in bare and full runs: about
  0.3 s of generated silence through `pw-play` inside `radiobox-piper`
  (`timeout -k 2 5` in the container, `timeout -k 2 15` on the host's
  `podman exec`). Only hosts whose verify manifest has `radiobox-pipewire`.
- On a stall (124, or 137 after the kill fallback), PW0 writes bounded,
  read-only diagnostics to `/var/lib/radiobox/diag/pipewire-stall-<ts>.txt`,
  restarts nothing, and fails once with the named cause. Z7 and ZW6 report
  `skipped — engine stall`.
- A probe that returns no result (transport failure) is its own named red.
- The VM-only self-heal (decision B) is a separate item (unit 2) in
  `deploy/test-all.sh`; this change never restarts anything.

## Risk

- On a healthy engine PW0 opens one silent, sub-second stream. Rollback:
  revert the commit.
