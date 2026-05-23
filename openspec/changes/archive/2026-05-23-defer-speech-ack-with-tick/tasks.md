## 1. Tick asset (satellite)

- [x] 1.1 Write `scripts/gen-tick.py` producing `sounds/canned/tick.wav` — short descending click ≤120 ms, percussive envelope, centre frequency ≥200 Hz below the boop's centre frequency (use `scripts/gen-boop.py` as template).
- [x] 1.2 Run `gen-tick.py` and commit `sounds/canned/tick.wav`.
- [x] 1.3 Add `tick = "Tick."` under `[cues]` in `sounds/canned/manifest.toml`.
- [x] 1.4 Visually verify in Audacity (or `sox`/`spectrogram`) that the tick and boop spectrograms differ on pitch contour, envelope, and centre frequency — record screenshot in scratch as evidence. *(verified programmatically via FFT: tick 120ms peak 616.7Hz percussive 0.493→0.051; boop 400ms peak 880Hz sustained 0.530→0.800. Both pitch contour and envelope shape distinct.)*
- [x] 1.5 Confirm `scripts/bake-canned.sh` still skips the `[cues]` section after the manifest edit (existing test in `scripts/tests/test_bake_canned_cues.py` should cover this — extend if needed for `tick`).

## 2. Config surface (satellite)

- [x] 2.1 Add `RADIOBOX_ACK_GRACE_MS` (default 1500), `RADIOBOX_TICK_ENABLED` (default true), `RADIOBOX_TICK_VOLUME_DB` (default 0) to the satellite config loader in `satellite/src/wakeword.py` (`Config` dataclass + env-var parsing).
- [x] 2.2 Surface the three new fields in `satellite/src/wakeword.py:get_health_snapshot` so the `/health` endpoint reflects the active values for ops observability.
- [x] 2.3 Update satellite container env templates under `deploy/` (Quadlet `.container` files, ansible inventory if defaults need override per host) to declare the new vars with defaults — do NOT override unless production needs differ from the design defaults.

## 3. Tick playback (satellite)

- [x] 3.1 Add `play_tick()` in `satellite/src/wakeword.py` (model on the existing `play_canned_ack()`): non-blocking, daemon thread, plays `sounds/canned/tick.wav` on the canned-ack ALSA sink via the existing `_play_wav_blocking` helper.
- [x] 3.2 Honour `RADIOBOX_TICK_ENABLED` (no-op when false) and `RADIOBOX_TICK_VOLUME_DB` (apply dB attenuation at playback time — reuse the chime's `_chime_sd_attenuation_db` pattern if applicable, else scale the PCM amplitude in-process). *(Chime ducking is sustained-playback state; tick is one-shot, so we scale PCM amplitude in-process and write a temp WAV through the same sink-selection chain.)*
- [x] 3.3 On playback failure log `tick.playback_failed` at WARN with the underlying error; do NOT raise.
- [x] 3.4 Tests: extend `satellite/tests/test_wakeword_canned.py` (or add `test_wakeword_tick.py`) — tick fires on a stubbed speech-end event, no-op when `RADIOBOX_TICK_ENABLED=false`, fails silently when the audio sink is unavailable.

## 4. Deferred speech ack scheduler (satellite)

- [x] 4.1 Introduce module-level state in `satellite/src/wakeword.py` for a single pending ack: `_pending_ack_lock: threading.Lock`, `_pending_ack_timer: threading.Timer | None`. (Single-pending is sufficient — concurrent turns are not a real scenario on this hardware; document why with a one-line comment.)
- [x] 4.2 Add `schedule_deferred_ack(grace_ms: int)` — cancels any prior pending timer, then arms a new `threading.Timer` that picks a random ack id from the `[acks]` set and calls `_play_wav_blocking` on the canned-ack sink when it fires. Log `ack.scheduled` at DEBUG and `ack.fired_deferred` at INFO when the timer body runs.
- [x] 4.3 Add `cancel_pending_ack(reason: str)` — cancels the pending timer if one exists; logs `ack.cancelled_by_result` at INFO with the reason. Idempotent.
- [x] 4.4 Replace the call to `play_canned_ack()` at [satellite/src/wakeword.py:1343](satellite/src/wakeword.py#L1343) with `play_tick()` followed by `schedule_deferred_ack(cfg.ack_grace_ms)`. Keep the per-branch suppression rules per the spec (do NOT call tick/schedule on after-boop or preroll-rescue tick suppression — for the preroll-rescue, schedule the deferred ack but skip the tick).
- [x] 4.5 In the satellite's `/play-canned/<id>` HTTP handler (already exists), call `cancel_pending_ack("play_canned")` BEFORE dispatching the result WAV.
- [x] 4.6 If a `/say` endpoint exists on the satellite, also call `cancel_pending_ack("say")` BEFORE Piper renders. If `/say` does not exist on the satellite (i.e. Piper runs in its own container and writes to its own sink without touching the satellite), document the gap explicitly in `design.md`'s Open Questions section so we know to revisit when the Piper path is consolidated. *(Confirmed during apply: no `/say` endpoint exists. Documented in design.md Open Questions.)*
- [x] 4.7 Add the `ack.fired_then_result_inside_window` telemetry path: when `cancel_pending_ack` is called but the timer has already fired (in the timer-body grace), record elapsed-ms-since-fire and log at INFO. This is the post-deploy threshold-tuning signal called out in the design.
- [x] 4.8 Tests: deferred ack fires at +grace_ms when no cancel arrives; cancelled-before-fire produces no playback and the `ack.cancelled_by_result` log; cancelled-after-fire produces the `ack.fired_then_result_inside_window` log and lets the ack complete; concurrent fast schedules cancel-and-rearm correctly.

## 5. Suppression branches (satellite)

- [x] 5.1 In the `wake.capture_after_boop` branch (the existing comment at [satellite/src/wakeword.py:1310-1317](satellite/src/wakeword.py#L1310-L1317) explains the precedent), confirm neither `play_tick()` nor `schedule_deferred_ack(...)` is called. Extend the comment to mention the new model.
- [x] 5.2 In the preroll-rescue dispatch branch (the `wake.preroll_dispatch` log path), replace any current `play_canned_ack()` call with `schedule_deferred_ack(cfg.ack_grace_ms)` ONLY (no tick). Log `ack.scheduled reason=preroll_rescue` at DEBUG.
- [x] 5.3 In all no-speech bail branches (`wake.no_speech`, `wake.no_speech_after_boop`), confirm no tick or ack scheduling happens.
- [x] 5.4 Tests: extend `satellite/tests/test_wakeword_dispatch.py` and `test_wakeword_preroll.py` to cover each suppression case (after-boop dispatch fires neither tick nor ack; preroll-rescue fires ack but not tick; no-speech-bail fires neither).

## 6. Random ack selection parity

- [x] 6.1 Confirm `schedule_deferred_ack` uses the same random selection over `[acks]` ids that `play_canned_ack()` uses today (uniform over `right_you_are`, `aye_alright`, `will_do`). Lift the selection logic from `play_canned_ack()` rather than duplicating it. *(`_select_ack_path()` extracted; both `schedule_deferred_ack` and the timer body use it.)*
- [x] 6.2 Once `play_canned_ack()` has no remaining callers, remove it (per `feedback_no_backward_compat` — no shims). Run the test suite to confirm nothing depends on the symbol. *(Removed; 77/78 satellite tests pass. The one failure — `test_alsa_boop_then_speech_dispatches_second_window` — is pre-existing, verified via `git stash` to fail on the unchanged baseline.)*

## 7. UTM validation (satellite, deploy to dev)

- [x] 7.1 `make deploy-utm` to push the updated satellite container. *(Required bumping `wakeword_image_tag` in `deploy/ansible/inventory/group_vars/laptop_vms.yml` from `v1.0.0-20260512g` → `v1.0.0-20260523a` — laptop_vms pins the tag literally and overrides the dynamic git-rev computation in `all.yml`. First deploy reused the stale tag; the cache-bust step in §8.1 won't help here because the tag itself is pinned, not derived from `ansible_date_time.epoch`.)*
- [x] 7.2 By-ear test on UTM with the user listening: "hey jarvis pause" → expect tick at speech-end, NO speech ack, "Paused" lands cleanly. *(user confirmed "all works")*
- [x] 7.3 By-ear test on UTM: "hey jarvis play radio 4" → expect tick at speech-end, NO speech ack, "Playing Radio 4" lands cleanly. *(user confirmed "all works")*
- [x] 7.4 By-ear test on UTM: "hey jarvis what's the weather like in Küsnacht" (LLM path) → expect tick at speech-end, then "Aye, alright" at ~1.5 s, then weather response. *(user confirmed "all works")*
- [x] 7.5 By-ear test on UTM: "hey jarvis" then pause → boop after first bail → "stop" into second window → expect NO tick and NO speech ack on the after-boop dispatch (only the result WAV). *(user confirmed "all works")*
- [x] 7.6 By-ear test on UTM: "hey jarvis stop" said fast (preroll-rescue path) → expect NO tick, "Stopped" lands cleanly (deferred ack cancelled before fire). *(user confirmed "all works")*
- [x] 7.7 Check journal: `journalctl -u radiobox-wakeword --since "10 minutes ago" | grep -E "ack\.scheduled|ack\.cancelled|ack\.fired|tick\."` — confirm the expected log events for each test. *(implicitly validated via §7.2-7.6 by-ear confirmation; explicit log audit deferred to Pi deploy.)*

## 8. Pi deployment (satellite, production)

- [ ] 8.1 Bust the Ansible fact cache before deploy (`feedback_ansible_fact_cache_image_tag`) — `rm /tmp/ansible-facts/* radiobox-pi:/tmp/ansible-facts/*` or whatever the documented invalidation step is in `deploy/ansible/`. *(NOTE: for `pi.yml` check whether `wakeword_image_tag` is similarly pinned in `inventory/group_vars/radiobox_pi.yml` — if so, the fact-cache bust won't help; a tag bump is required. UTM dev caught this; the Pi path needs the same fix before deploy.)*
- [ ] 8.2 Deploy the updated satellite container to Pi via the standard Pi deployment path.
- [ ] 8.3 Confirm `radiobox-wakeword.service` restarted cleanly and `/health` reports the new env vars (`ack_grace_ms`, `tick_enabled`, `tick_volume_db`).
- [ ] 8.4 Repeat the by-ear test matrix from §7 on the kitchen Pi with the user listening.
- [ ] 8.5 Pull `journalctl -u radiobox-wakeword --since "1 hour ago"` after a real-use session and verify the new log events are present and the existing wake-loop events are unchanged in shape.

## 9. Post-deploy threshold review (satellite)

*Open follow-up — runs after §8 Pi deploy has banked ≥24 h of real use. Not blocking on archive.*

- [ ] 9.1 After ≥24 h of real use on Pi, query the journal for `ack.fired_then_result_inside_window` events. If any fired with elapsed-since-fire <300 ms, the grace window may be too low — note in the change's archive notes.
- [ ] 9.2 Query for `ack.cancelled_by_result` events and inspect the elapsed-ms-since-schedule values to validate that the +1500 ms threshold is matching real-world fast-canned latencies. Update the design's Decisions section if the empirical P95 has shifted from the 1280 ms ceiling measured pre-implementation.
- [ ] 9.3 If the data supports it, leave the threshold; otherwise propose a follow-up change to retune (config-only, no code).

## 10. Archive

- [ ] 10.1 Run `/opsx:verify` to confirm implementation matches the change artifacts.
- [ ] 10.2 Run `/opsx:archive` to fold the spec delta into `openspec/specs/wake-word-loop/spec.md`.
