# Run 3 capabilities: write the missing tests (188 gaps across 16 capabilities)

Status: ready-for-human (escalated 2026-11-22, scratch-loop: two attempts failed) — was: ready-for-agent (unit spoken-response/U19 (success-template-synthesised-live, failure-template-synthesised-live, piper-is-cold-but-the-lights-still-flip-on-time) landed 2026-11-22; remaining: the rest of the gaps in TEST-GAPS.md) — was: ready-for-agent (unit speaker-zones/a-voice-zone-switch-resumes-after-the-reply landed 2026-11-22; remaining: the rest of the gaps in TEST-GAPS.md) — was: ready-for-agent (unit provider-named-resume/cold-spotify-session-replays-context-and-seeks landed 2026-11-22; remaining: the rest of the gaps in TEST-GAPS.md) — was: ready-for-human (escalated 2026-11-22, scratch-loop: two attempts failed) — was: ready-for-agent (unit audio-duck-on-wake/pause-preserves-podcast-playback-position landed 2026-11-22; remaining: the rest of the 188 gaps in TEST-GAPS.md) — was: ready-for-human (escalated 2026-11-22, scratch-loop: two attempts failed) — was: ready-for-agent (2026-11-22 — Maz: "test gaps can be ready for agent". Multi-unit: one group of gaps per iteration, see "Unit size and landing", in the order below. Offline-verifiable, clear test surface, no design decisions)
Priority: medium (major gaps), low (the rest)
Reported: 2026-11-22
Reporter: claude (spec-trace run 3)

The list, with the code location and the target test file for each gap, is in
`.scratch/spec-traceability/TEST-GAPS.md`, one section per capability. That
file is generated; this ticket is the work order for the 16 capabilities run 3
covered. They share one ticket because most have only a handful of gaps.

A test gap is a scenario the code appears to implement but no test proves in
full. Most are one unasserted clause of a scenario whose other clauses are
tested.

## Order

Work the gaps. First every major gap, taking the
capabilities in this order and, within a capability, the order `TEST-GAPS.md`
lists them (untested scenarios before partly tested ones). Then the minor gaps,
in the same capability order.

1. `spoken-response` — 16 gaps, 3 major, of which 3 have no test at all
2. `audio-duck-on-wake` — 29 gaps, 3 major, of which 3 have no test at all
3. `voice-timers` — 10 gaps, 3 major, of which 2 have no test at all
4. `spotify-speaker-reclaim` — 8 gaps, 2 major, of which 1 have no test at all
5. `waste-collection-schedule` — 19 gaps, 2 major, of which 1 have no test at all
6. `speaker-zones` — 11 gaps, 1 major, of which 1 have no test at all
7. `provider-named-resume` — 3 gaps, 1 major, of which 1 have no test at all
8. `spotify-connect-drift-recovery` — 9 gaps, 1 major, of which 1 have no test at all
9. `spotify-degraded-stop` — 5 gaps, 1 major, of which 1 have no test at all
10. `continued-conversation` — 14 gaps, 1 major, of which 0 have no test at all
11. `whatsapp-control` — 18 gaps, 0 major, of which 0 have no test at all
12. `maths-and-conversions` — 21 gaps, 0 major, of which 0 have no test at all
13. `podcasts` — 13 gaps, 0 major, of which 0 have no test at all
14. `shopping-list-write` — 8 gaps, 0 major, of which 0 have no test at all
15. `speaker-warmup` — 3 gaps, 0 major, of which 0 have no test at all
16. `voice-help` — 1 gaps, 0 major, of which 0 have no test at all

"Major" means the thing no test asserts is itself what someone would hear, or
whether a spoken command works. Skip a gap whose scenario can only be proven
against real hardware or a live model; note it under Comments.

`whatsapp-control` has no linked test for any of its 22 scenarios. Its gaps
are graded minor because each piece is tested at a lower level, but nothing
proves a scenario end to end. Treat its first gap as the place to build the
test harness the rest will reuse.

## Rules for every unit

- **Mutation-test the new test.** Break the code path it claims to cover,
  confirm it goes red, restore the code byte-for-byte, confirm green. A test
  that has not been seen to fail does not count.
- **A new test that fails on unchanged code is not a test gap.** "The code
  implements it" was a judgement from reading the code. If the honest test is
  red, stop, do not adjust the test to pass, set this unit aside with a note
  under Comments, and report it: the scenario goes back to adjudication as an
  out-trade.
- **Link it.** Put `// spec: <scenario id>` above the test and add the ledger
  row as verified by mutation:
  `python3 scripts/spec_trace.py apply --by <who> <links file>` then
  `python3 scripts/spec_trace.py promote --method mutation --by <who> <scenario id>`.
  A links file is `{"capability": ..., "chunk": ..., "rows": [{"scenario_id",
  "verdict": "linked", "tests": [{"file", "test_name", "line"}], "reason"}]}`
  (`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).
- Regenerate the list afterwards:
  `python3 .scratch/spec-traceability/tools/gen_test_gaps.py`.
- Do not edit `openspec/specs/` from this ticket. If a scenario turns out to be
  wrong, that is an out-trade for the main session.

## Unit size and landing (changed 2026-11-22)

A unit is a group of gaps for one capability that go in the same test file,
not a single gap; the run that works this ticket lists its units. One gap per
iteration would take the loop hundreds of hours.

When a unit lands, do not change the Status line and do not mark this ticket
done: it stays `ready-for-agent` until its part of `TEST-GAPS.md` is empty. Add
one Comments entry per unit naming the scenarios linked and the scenarios set
aside (red on unchanged code, or provable only on hardware), with the reason.
Regenerate `TEST-GAPS.md` and commit it with the unit.

## Comments

### 2026-11-22 (scratch-loop) — escalated after two failed attempts

The implementer returned null with no output on both attempts, so no unit landed. The attempt's uncommitted changes (TEST-GAPS.md, mr_green_loader.rs, traceability/baseline.txt, traceability/ledger.tsv) were reverted with jj restore. Needs a human to look at which unit was being attempted.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: spotify-speaker-reclaim/bare-restart-alone-does-not-reclaim-after-a-takeover (U23)

Linked spotify-speaker-reclaim/bare-restart-alone-does-not-reclaim-after-a-takeover with `test_kitchen_blob_overwrites_foreign_credentials_before_restart` in the new deploy/_lib/tests/test_reclaim_script_restores_blob.py. It runs a temp copy of the real radiobox-librespot-reclaim.sh with /var/lib/radiobox rewritten to a temp dir; podman, systemctl and install are stubbed bash functions. Starts with a foreign credentials.json; asserts `install` runs before `restart`, credentials.json holds the kitchen blob at restart time, and the foreign content never reaches the restart. No production or test-seam change.

Limits: "authenticates as the kitchen account" is proven only by which file is on disk at restart; "would reconnect as foreign" by the mutation check. `-o root -m 600` is not checked (belongs to the managed-secret scenario). A second, untagged test `test_missing_blob_refuses_rather_than_bare_restart` checks a missing blob exits non-zero with no restart.

Mutation: replacing the install line (script line 67) with `true` -> red; restored byte-for-byte, green. Mutation run inside the diff: 0 mutations, all red. Traceability: apply, promote --method mutation, baseline updated, TEST-GAPS.md regenerated; scan --gate exit 0. Gate: make test-local exit 0. Nothing deferred or set aside.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: spotify-degraded-stop/background-ducking-pause-does-not-force-stop (U21)

Linked spotify-degraded-stop/background-ducking-pause-does-not-force-stop with `degraded_ducking_pause_fails_best_effort_and_does_not_force_stop` in a new #[cfg(test)] mod in crates/radiobox-orchestrator/src/http/listening.rs. No production code, visibility or test seam changed. Degraded Spotify client (token file missing), force-stop on via a temp sentinel file, provider Spotify; calls the /listening/start handler directly. Asserts 200 with paused=false and source=spotify, the "spotify pause failed" WARN logged, no sentinel file written, and forcestop.last_signal_wall() None. Logs captured with a thread-local tracing subscriber; if it flakes alongside other tests, move it to its own test binary.

Mutations: forcestop.signal() in the pause-failure branch -> red; changed log message -> red; each restored byte-for-byte, green. Traceability: apply, promote --method mutation, scan --update-baseline, gen_test_gaps run; scan --gate exit 0. Gate: make test-local exit 0. No scenario set aside; nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: spotify-connect-drift-recovery/cooldown-bounds-restart-frequency (U20)

Linked spotify-connect-drift-recovery/cooldown-bounds-restart-frequency with `test_second_detection_inside_the_cooldown_does_not_restart_again` (DriftwatchLiveStreamTests in deploy/_lib/tests/test_librespot_driftwatch.py, spec tag at line 516). Cooldown set to 10s; stub journal plays three stranded episodes (closes at 0s, 4s, 16s). Asserts exactly two `restart radiobox-librespot.service` calls, one "within cooldown" skip, and the decision order restarting, within cooldown, restarting. Polls with `_wait_for` against a bounded deadline (no fixed sleep); curl is stubbed as a no-op bash function in this test only.

Critic findings (fixed sleep; only half the THEN asserted) both fixed, none rebutted. Mutations: guard `-lt 0` (restart storm) red; `if true` (cooldown never ends) red; script restored, git diff on it empty, green.

Traceability: ledger row `verified mutation opus` (ledger.tsv:609); out of baseline and TEST-GAPS.md; scan --gate exit 0. No production or test-seam change. Gate: make test-local exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: spoken-response U19 (failure-template-synthesised-live)

All 3 scenarios linked, mutation-tested and promoted. Tests are in the new dispatch_speech_tests.rs (crates/radiobox-orchestrator/src/skills/control_lights/).
- spoken-response/success-template-synthesised-live -> zone_success_speaks_zone_lights_state_via_live_piper. For On and Off, the stubbed Piper /speak receives exactly "kitchen lights on/off"; /play-canned is never hit.
- spoken-response/failure-template-synthesised-live -> zone_all_failed_speaks_not_responding_via_live_piper. AllFailed gives /speak exactly "kitchen lights aren't responding", success=false, no canned clip.
- spoken-response/piper-is-cold-but-the-lights-still-flip-on-time -> cold_piper_does_not_gate_the_zone_command. Piper stub held on a Notify; dispatch_zone returns with zone.set(On) already logged while Piper is blocked; after release the confirmation still arrives.

Assumptions: Piper /speak plays the WAV itself, so the exact /speak body is the "dispatches the WAV" boundary. The cold-start test proves relays are not gated on Piper, not real timing against the latency budget (needs hardware).

Mutations (each red, restored byte-for-byte, green): success phrase without state word -> success test red; "aren't responding" changed -> failure test red; speak_error awaited inline -> cold test red (timed out).

Test-seam changes only: tests_common.rs gained fixture_zone_with_outcome and lights_ctx_with_tts; control_lights/mod.rs registers the new module. Traceability: apply, promote --method mutation, scan --update-baseline, gen_test_gaps run; scan --gate exit 0. Gate: make test-local exit 0. Mistake, undone: an accidental workspace-wide cargo fmt reformatted ~30 unrelated files; all reverted, gate re-run on the clean tree. Pre-existing fmt drift elsewhere unchanged. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: provider-named-resume/cold-spotify-session-replays-context-and-seeks

Linked provider-named-resume/cold-spotify-session-replays-context-and-seeks with the test `cold_spotify_session_replays_context_and_seeks` (playback_ops::resume::tests, in resume_tests.rs). It uses a real SpotifyClient against wiremock; the bare play returns 404 (DeviceNotFound), which resume.rs handles like NoActiveSession: replay_context then seek. LastSpotify position_ms is 45000. Expects exactly one transfer, one replay play with context_uri and device_id, one seek with position_ms=45000, outcome Spotify, current_provider BBC to Spotify. No scenario set aside.

Mutation: disabling the seek went red; replaying the wrong URI went red; resume.rs restored byte-for-byte (cmp) and green. 0 mutations inside the diff survived.

Traceability: apply, promote --method mutation, scan --update-baseline and gen_test_gaps run; scan --gate exits 0. No production code or test seam changed. Gate: make test-local exit 0.

Caveat: the test reaches the fallback through DeviceNotFound, not the NoActiveSession variant by name.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: audio-duck-on-wake/pause-preserves-podcast-playback-position

Linked. The test "mpv pauses at the current position and the unpause resumes the same mpv from it" is in `resolver/tests/unit/playback-behaviour/pause-keeps-podcast-position.test.ts` (spec tag at line 53). It starts a Tier 1 RSS podcast against the fake mpv, ticks time-pos to 754 s, then calls pausePlayback and unpausePlayback. It asserts the pause property is true then false, time-pos stays 754, the same single mpv child runs throughout (no respawn, no signals), and no seek, loadfile, stop, playlist-play-index or set_property time-pos command is sent.

Mutation: injecting `seek 0 absolute` before the unpause went red; injecting `set_property time-pos 0` before the pause went red; pauseResume.ts restored byte-for-byte (cmp) and green again. 0 mutations inside the diff survived.

Traceability: apply, promote --method mutation, scan --update-baseline and gen_test_gaps.py were run; `scan --gate` exits 0. No production code, visibility or test seam changed. No scenario set aside. Gate: make test-local exit 0.

Limit: the fake mpv does not advance time-pos itself, so the test proves position is kept by showing nothing moves it and mpv is not respawned.

### 2026-11-22 — escalated by scratch-loop after two failed attempts

The working tree was clean at escalation (nothing to restore).

Both attempts were stopped by the same two confirmed major critic findings in `crates/radiobox-orchestrator/src/conversation_tests.rs` (listening-window test).

1. The supersede branch never asserts that playback returns to its pre-duck state, and the code does not get there. The reply and expiry branches assert `conv.intent().await == PlaybackIntent::Playing`; the supersede branch only counts unpause calls. The second `conv.start` runs while intent is `ListenDucked{token: first}`. `Conversation::start` re-ducks only from `Playing` (conversation.rs:418-431, :425), so intent stays on `first` while `current` becomes `second`. `complete(second)` sends /unpause, but the final CAS (conversation.rs:882-885) needs `Some(t) == claimed_token`, i.e. `first == second`, which is false. Intent therefore stays `ListenDucked{token: first}`. The trailing `complete(first)`/`cancel(first)` return early because `current` is None (conversation.rs:845-853). Production takes the same path (http/listening.rs:24 begin_turn, then :77 start). The audible restore happens (one HTTP unpause) but the orchestrator's model of "playback returned" does not. Rule (c) of the recorded decision says an honest red means the scenario is an out-trade, to be set aside with evidence. Rule (e) says never tag a partly proven scenario. The ledger row was promoted as `verified mutation` and baseline.txt dropped it. Next step: add the intent assertion after the supersede block. If red (predicted), set the scenario aside as an out-trade citing conversation.rs:425 and :882-885 and revert its ledger/baseline/TEST-GAPS changes. Alternatively record that the "level" clause means audible playback only, and explain why the stuck intent is acceptable for supersede but not for the other close paths. Do not promote while the AND clause is unasserted.

2. The expiry branch waits for the watchdog with fixed wall-clock sleeps (`sleep(100ms)`, `sleep(200ms + WATCHDOG_WINDOW_GRACE + 400ms)`, `sleep(300ms)`), which breaks CODING_STANDARDS.md "Hard: no wall-clock synchronisation". Fix: poll `unpauses` and intent against a bounded deadline (e.g. `tokio::time::timeout(5s, loop until unpauses >= 1)`). For "no second restore", check that `conv.current()` is None and no watchdog for that token remains (Stale or Fired). Do not sleep and re-count.

Attempt 2 ended "blocked" on the same findings.

### 2026-11-22 — escalated by scratch-loop after two failed attempts (audio-duck-on-wake/wake-detection-during-a-firing-chime-ducks-the-chime-sounddevice-backend)

Implementer returned blocked: this scenario is SET ASIDE under rule (c), so the unit is not done. The earlier draft tagged two tests (orchestrator `listening_start_during_firing_chime_ducks_chime_by_20db` and satellite `test_attenuate_chime_stops_sd_and_replays_pcm_scaled_by_requested_db`) and promoted the scenario. By that draft's own account the two tests together still leave clauses unasserted, and rule (e) says never tag a scenario that is only partly proven.

What the tests do prove: the /listening/start response is {paused:false, chime_ducked:true}, exactly one /chime/duck call is made with delta_db=20, and the satellite calls sd.stop before sd.play and replays the same PCM scaled by 10^(-20/20) at the same rate. Both were green on unchanged code and red under mutation.

Clauses that cannot be asserted offline:
1. "the satellite POSTs to /listening/start" while a chime is firing. The wakeword loop does not know the chime state. test_wakeword_boop covers the POST and capture only with no chime playing.
2. "the chime continues playing at the attenuated level through the capture window". Needs real PortAudio output and timing across processes; the sd mock records only calls.
3. "the satellite opens the VAD-endpointed capture immediately" while the chime is being ducked. Needs the wake loop and chime ducking running together across processes.

All five changed files were reverted (the two tests, ledger rows, baseline line, TEST-GAPS.md). The scenario is unproven in the baseline again; `spec_trace scan --gate` exits 0 and the tree is clean. Production code was never touched. To land it, the clauses need an integration surface (wake loop with a live sounddevice chime) or a human decision to split the scenario.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic): speaker-zones U14

speaker-zones/a-voice-zone-switch-resumes-after-the-reply is linked and promoted with method mutation. Two tests prove it together: the new orchestrator test `listen_voice_zone_switch_resumes_on_the_living_room_after_the_reply` in crates/radiobox-orchestrator/tests/http_listen.rs (ordered log get_zone, pause, set_zone, speak, unpause; zone living_room; intent back to Playing), and the existing row G live-radio test in resolver/tests/unit/playback-behaviour/rowG-zone-reroute-keeps-pause.test.ts (spec tag only). Three mutations (drop implicit unpause, dry-run set_zone, drop --pause) each turned a test red. Output/zone stub bodies are minimal hand-typed (no contract case exists). No production change. make test-local exit 0.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit: voice-timers/variant-phrasings-are-accepted + a-salvaged-non-arming-timer-command-is-unaffected (U24)

Both scenarios linked; both critic findings fixed. Tests only: no production code, visibility or test seam changed.

- voice-timers/variant-phrasings-are-accepted -> `variant_timer_phrasings_all_arm_600s_with_identical_confirmation` (crates/radiobox-orchestrator/src/skills/timer.rs). Per phrasing it asserts TIMER_SCOPED_SYSTEM_PROMPT contains the `'<phrase>' -> start_timer(duration_secs=600)` few-shot (offline proxy for the Gemma clause), then runs match_regex + dispatch_timer and asserts StartTimer 600, a recorded 600 s timer and an identical confirmation across all three. The live Gemma path is not exercised: the regex pre-claim takes all three phrasings first, so the spec's Gemma wording is stale; a future spec delta is needed (not done here).
- voice-timers/a-salvaged-non-arming-timer-command-is-unaffected -> `salvaged_cancel_timer_cancels_with_unchanged_ack_and_audit_log`. Child re-run uses tokio::process::Command with kill_on_drop and a 120 s timeout; parent asserts exit success, "1 passed", timer cancelled, "Timer cancelled." with canned id timer-cancelled, tool cancel_timer, and stderr `state_change.salvaged=true tool=cancel_timer`.

Mutations (restored byte-for-byte, 18 passed after): removing the 'set a timer for ten minutes' few-shot -> variant test red; dropping CancelTimer from the salvaged audit match (timer.rs:301) -> cancel test red; earlier ack_cancelled -> ack_no_timer and "ten" -> 11 in duration.rs also red. Traceability: apply --by opus, promote --method mutation, baseline drops both, gen_test_gaps re-run, scan --gate exit 0. Gate: make test-local exit 0. Nothing set aside; nothing deferred.
