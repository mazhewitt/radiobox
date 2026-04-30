## 1. Direct Voice Stop E2E

- [ ] 1.1 [vm] Add a deploy-side `play-stop-fixture-e2e.sh` script that targets the configured VM through `deploy/lib/remote.sh` and skips cleanly when no target is configured.
- [ ] 1.2 [vm] Have the script POST `sounds/play-desert-island-discs.wav` to orchestrator `/listen` and assert `tool=play_podcast`, Desert Island Discs entity/result metadata, and resolver `/state=playing`.
- [ ] 1.3 [vm] Have the script POST `sounds/stop.wav` to orchestrator `/listen` while playback is active and assert `tool=playback_control`, action `stop`, and resolver `/state` becomes `idle` or `stopped`.
- [ ] 1.4 [vm] Add diagnostics to the script for recent orchestrator logs, resolver logs, resolver `/state`, and active mpv process/container state when any assertion fails.

## 2. Wakeword Fixture Stop E2E

- [ ] 2.1 [satellite] Add or document a real-voice wake-word stop fixture path, defaulting to `/opt/radiobox/fixtures/wake-stop.wav`, containing the wake phrase followed by "stop".
- [ ] 2.2 [satellite] Extend setup/provisioning as needed so the wake stop fixture is copied to the guest alongside existing wake-word fixtures, or make the test skip explicitly when it is absent.
- [ ] 2.3 [satellite] Add a wakeword fixture stop E2E that starts playback, switches `radiobox-wakeword.service` to fixture mode with the wake stop fixture, restarts the service, and asserts wake detection plus `/listen` dispatch.
- [ ] 2.4 [satellite] Assert the wakeword fixture stop E2E reaches resolver `/state` of `idle` or `stopped` and prints wakeword, orchestrator, resolver, and mpv diagnostics on failure.
- [ ] 2.5 [satellite] Restore `/etc/radiobox/wakeword.env` and restart `radiobox-wakeword.service` after the fixture test, including failure paths.

## 3. Lima And UTM Validation

- [ ] 3.1 [vm] Run the direct voice stop E2E against the Lima deploy target and record the expected pass/skip behavior in deploy documentation.
- [ ] 3.2 [satellite] Run the wakeword fixture stop E2E against the Lima deploy target and record expected pass/skip behavior when the wake stop fixture is unavailable.
- [ ] 3.3 [vm] Run the same direct voice stop E2E against the UTM deploy target via `VM_PROVIDER=ssh`.
- [ ] 3.4 [satellite] Run the same wakeword fixture stop E2E against the UTM deploy target via `VM_PROVIDER=ssh`.

## 4. Manual UTM Wakeword Checklist

- [ ] 4.1 [satellite] Update `deploy/utm/README.md` with a manual "Hey Jarvis stop" checklist that starts playback first, restores ALSA wakeword mode, and watches wakeword, orchestrator, and resolver logs.
- [ ] 4.2 [satellite] Document the failure-classification table: no wake detection, dispatch failure, missing `/listen`, wrong tool/action, resolver stop failure, and mpv/audio cleanup failure.
- [ ] 4.3 [satellite] Include the exact resolver `/state` and process-state probes operators should run after saying "Hey Jarvis stop".

## 5. Verification

- [ ] 5.1 [mac-studio] Run shell syntax checks for any new or changed deploy scripts.
- [ ] 5.2 [mac-studio] Run relevant Rust tests for orchestrator voice/playback-control behavior if code changes are needed.
- [ ] 5.3 [mac-studio] Run relevant resolver tests if playback-state or stop diagnostics change.
- [ ] 5.4 [vm] Run the new E2E scripts against Lima, then against UTM, before attempting live manual wakeword validation.
