# Three minor defects found while writing the missing tests (lanes run 6)

Status: ready-for-human (unit 1 only: escalated 2026-11-24, needs a decision between options (a) and (b) in Comments; units 2 and 3 landed 2026-11-24) — was: unit 2 landed 2026-11-24; remaining: unit 1 (escalated, needs human decision), unit 3 — was: ready-for-human (escalated 2026-11-24, scratch-loop: two attempts failed) — was: ready-for-agent (2026-11-24 — three independent units, each specified and offline-verifiable; do one per iteration)
Priority: low
Reported: 2026-11-24
Reporter: claude (test-gap lanes run 6, workflow run `wf_e7439b0a-27d`; evidence per scenario in `.scratch/spec-traceability/SET-ASIDE.tsv`)

In each unit the spec is right and the code does not do it: an honest test
was red on unchanged code. Do not edit `openspec/specs/` from this ticket.

For every unit: failing test first, mutation-test it, tag the test with the
scenario id, record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`, and remove the scenario's line from
`SET-ASIDE.tsv`.

## Unit 1 — `/resolve/candidates` skips the browser and VPN readiness gates

Scenarios: `vm-service-health/resolver-refuses-browser-driven-tier-3-when-the-browser-is-down`,
`vm-service-health/resolver-refuses-on-demand-tier-2-and-tier-3-when-vpn-is-unavailable`.

The spec says any request that needs the browser for Tier 3 gets
`503 browser_unavailable` while the browser is not ready, with no browser
operation attempted, and that an on-demand request needing Tier 2 or Tier 3
with a non-UK exit gets `503 vpn_unavailable` without attempting either tier.
`/resolve`, `/resolve/chosen` and `/play` do this. `/resolve/candidates` does
not: `resolveRoute.ts:34` calls `Resolver.searchAudio`
(`resolver/index.ts:62-69`), which calls `deps.getPage()` and runs the Tier 3
search with neither `ensureBrowserReady` nor `ensureVpnReady`
(`cascade.ts:15`; the gates are at `cascade.ts:107` and `:252`). With a
crashed browser, `getPage` throws a plain `Error('Browser crashed; recovery in
progress')` (`browser.ts:212-213`), which matches none of
`FATAL_BROWSER_ERROR_PATTERNS` (`browser.ts:16-21`), so the answer is
`502 upstream_bad` (`errorMapping.ts:61-65`).

Build: gate `searchAudio` the way the other entry points are gated. Check
what the orchestrator does with each error kind before changing the status
(`crates/radiobox-orchestrator/src/resolve/`): the ranked on-demand path calls
this route, and since 2026-08-08 a blocked exit degrades to tier 1 instead of
failing; keep that.

This changes a resolver response for existing conditions. Regenerate the
contract fixtures (`cd resolver && npx vitest run tests/contract -u`), read
the `contracts/` diff, and fix the `resolve::*` types if
`cargo test -p radiobox-orchestrator --lib contracts` goes red. Never
hand-edit `contracts/resolver/`.

Test surface: resolver vitest on the route, browser double crashed, and VPN
status double non-UK.

## Unit 2 — a no-change ASR deploy does not check the listener

Scenario: `asr-server/ansible-deploy-is-idempotent-and-verifies-the-listener`.

The spec says `make deploy-macstudio` waits up to 300 seconds for the bound
port and exits non-zero if it did not come up. On a run where nothing
changed, `deploy/ansible/roles/macstudio_asr_server/tasks/reload_service.yml:6-11`
runs `meta: end_play`, and `main.yml:17-18` imports `health_check.yml` after
it, so the `wait_for` (`health_check.yml:20-25`) and the PID check (`:27-32`)
are skipped. A no-change deploy against a crashed or unloaded asr-server exits
0. The other clauses hold (install, bootout and bootstrap only on change;
`changed=0` on a rerun).

Build: run the health check on every run. Either import it before the
`end_play`, or replace `end_play` with `when:` guards on the bootout and
bootstrap tasks. `deploy/ansible/macstudio.yml:20-24` documents why
`end_play` is there; keep what it protects.

Test surface: `deploy/_lib/tests/` on the parsed role (task order and
conditions). Do not run the playbook from a test.

## Unit 3 — an attenuated chime is never restored on the sounddevice backend

Scenario: `audio-duck-on-wake/chime-attenuation-is-restored-after-the-listening-window-completes`.

Not audible on the Pi or the dev VM: both play the chime with `pw-play`,
where the duck silences the chime and the restore is a no-op by design. The
defect is in the `sounddevice` backend only.

The spec says the satellite stops the attenuated playback and replays the
chime at full volume. `attenuate_chime` (`satellite/src/chime_control.py:164`)
calls `sd.stop()` then `sd.play(scaled)`. `sd.stop()` closes the stream, whose
finished callback releases the `sd.wait()` that
`_play_chime_via_sounddevice` is blocked in (`satellite/src/chime.py:174-198`);
its `finally` clears `_chime_sd_active`, `_chime_sd_arr` and `_chime_sd_rate`.
When `/chime/restore` arrives, `restore_chime` (`chime_control.py:195-201`)
sees no active chime and returns False. The chime stays attenuated.

Build: keep the chime's PCM and rate available to `restore_chime` across the
duck (do not let the first playback's `finally` clear them while a duck is in
force), and clear them when the restored or attenuated playback ends.

Decide first whether the backend is still wanted: if `sounddevice` chime
playback is dead code since PipeWire, deleting it and the scenario clause is
the better fix, and that is a spec change for the main session, not this
ticket.

Test surface: `satellite/tests/` with a `sounddevice` double that is faithful
to the library (stop() fires the finished callback), driving
`play_chime_blocking` on a thread. The lane's attempt did this and failed at
`assert chime_control.restore_chime() is True`.

## Comments

### 2026-11-24 — scratch-loop escalation (Unit 1, two attempts failed)

Implementer returned pushback: two things in Unit 1 contradict each other. The spec scenarios call for a 503 when VPN or the browser is down, but the recorded decision says to keep the 2026-08-08 fallback where a blocked exit degrades to Tier 1, and the orchestrator cannot do both on /resolve/candidates. Either choice needs a human decision:

(a) Gate Tier 3 only inside `searchAudio`. Skip the browser search, with a `skip_reason` on the span, and still return the Tier 1 candidates with a 200. Response shape and contracts stay the same and degraded mode is kept. However, the route would not return the spec'd 503, so the two vm-service-health scenarios would only be partly proven on this route.

(b) Gate the whole route and return the 503. This needs an orchestrator change so `resolve_programme` falls back to Tier 1 or podcast-only results on `vpn_unavailable` or `browser_unavailable`. It also needs a new `errors/browser_unavailable` contract case added on the resolver side first. That is more than this unit's scope.

Recommendation: (a), plus a spec clarification that the ranked candidate search degrades to Tier 1 rather than refusing.

No working-tree changes were present to revert (`jj diff --stat` was empty).

### 2026-11-24 — Unit 2 landed (scratch-loop, opus-implementer + adversarial-critic)

Unit 2 is done. The asr-server deploy now runs its health check (the port wait and the PID check) on every run, including runs where nothing changed. Before the fix, `reload_service.yml` used `meta: end_play`, which ended the play before `health_check.yml` ran, so a deploy against a dead asr-server could exit 0.

The fix removes the end_play task. The bootout and bootstrap tasks instead each carry `when: radiobox_asr_binary_changed or radiobox_asr_model_changed or radiobox_asr_plist_changed`. The three flags are always set by install_binary, install_model and install_plist, so the guards never hit an undefined variable. Comments updated in `reload_service.yml` and `macstudio.yml`; the separate-play comment now names turn_audit's end_play, which still exists.

Test added: `deploy/_lib/tests/test_asr_server_deploy_health_check_every_run.py::test_health_check_runs_on_every_run_and_reload_is_guarded`, tagged with the scenario. It checks the import order in main.yml, that no imported task file contains end_play, that both launchctl tasks are guarded by all three flags, and that health_check.yml has no `when:` and keeps `timeout: 300` and the empty-PID `failed_when`. It failed before the fix. Mutations: 3 inside the diff (drop one flag from the bootstrap guard, restore end_play, and the missed bootout guard caught during the first edit), all red.

`test_asr_server_model_swap.py` also asserted on the old end_play task, so it now checks the guarded bootout and bootstrap tasks.

Traceability: `spec_trace apply`, `promote --method mutation`, `scan --update-baseline`; baseline not hand-edited; line removed from SET-ASIDE.tsv; `scan --gate` clean. Gate: make test-local exit 0. Deferred: playbook not run and nothing deployed.

### 2026-11-24 — Unit 3 landed (scratch-loop, opus-implementer + adversarial-critic)

Unit 3 is done. The duck and the restore each bump a replay generation (`_begin_sd_replay` in `satellite/src/chime_control.py`). The playing thread in `satellite/src/chime.py` `_play_chime_via_sounddevice` follows each replay with `sd.wait()` instead of letting its finally clear the chime state; state is cleared only when the final replay ends.

Test: `satellite/tests/test_audio_duck_on_wake.py::test_sounddevice_chime_duck_then_restore_replays_full_volume_pcm`. The retry fixed the critic's finding: `_FaithfulSd` records which stream a caller is blocked on in `wait()` and has `await_waiter_on(n, timeout)`, so the test synchronises on that with a deadline and no sleeps. Reverting chime.py and chime_control.py makes it fail every time at the stream-2 wait. Mutations: 1 inside the diff, red.

Traceability: ledger row (verified/mutation) added, scenario dropped from baseline.txt, SET-ASIDE.tsv row removed. Gate: make test-local exit 0 on the second run (the first went red on an unrelated flaky orchestrator test, `watchdog_reaps_an_unanswered_follow_up_window_after_its_deadline_plus_grace`, which passed 3/3 alone). Nothing deployed.
