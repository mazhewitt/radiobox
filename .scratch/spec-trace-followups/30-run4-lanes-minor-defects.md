# Four minor defects found while writing the missing tests (lanes run 4)

Status: done (implemented 2026-11-24) — was: units 1, 2, 3 landed 2026-11-24; remaining: unit 4 — ready-for-agent (was: units 1, 2 landed 2026-11-24; remaining: units 3, 4 — ready-for-agent (was: unit 1 landed 2026-11-24; remaining: units 2, 3, 4 — ready-for-agent (was: ready-for-agent (2026-11-24 — four independent units, each specified and offline-verifiable; do one per iteration))))
Priority: low
Reported: 2026-11-24
Reporter: claude (test-gap lanes run 4, workflow run `wf_0c948834-d7e`; evidence per scenario in `.scratch/spec-traceability/SET-ASIDE.tsv`)

In each unit the spec is right and the code does not do it: an honest test
was red on unchanged code. Do not edit `openspec/specs/` from this ticket.

For every unit: failing test first, mutation-test it, tag the test with the
scenario id, record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`, and remove the scenario's line from
`SET-ASIDE.tsv`.

## Unit 1 — a failed weather fetch is recorded as a success

Scenario: `weather-forecast/open-meteo-5xx-is-treated-as-fetch-failure`.

The spec says the activation record reflects `state: "fetch_failed"`, and the
requirement ("Fetch failure speaks an error template") says the record SHALL
carry `state: "fetch_failed"` and an error field. The spoken part is right:
the error template is spoken and no prose call reaches Ollama. The record is
not: with open-meteo answering 500, the persisted activation is
`{"intent": {..., "command": "weather_query"}, "outcome": "success", ...}`
with no state and no error. `serialize_event`
(`crates/radiobox-orchestrator/src/activations.rs:200-260`) writes only an
`Outcome` (success / error / refused) and an optional error, and the
fetch-failure branch (`src/skills/weather/dispatch.rs:126-140`) returns
`Ok(weather_outcome(...))`. `fetch_failed` appears only in the HTTP response's
`result.state`.

Effect: the nightly voice-turn audit counts a failed weather turn as a
success.

Build: make the fetch-failure turn record a non-success outcome with an error
naming `fetch_failed`. Check how the other weather failure states
(`gemma_error`, geocode failures) are recorded and treat them the same way;
say in the report if they have the same gap.

Test surface: `crates/radiobox-orchestrator/tests/` with the open-meteo stub
answering 500, a Piper capture stub and activations enabled (the lane's
attempt did exactly this through `/listen`); read the persisted record.

## Unit 2 — the answer plays over a deferred ack that is still playing

Scenario: `wake-word-loop/result-arrives-after-deferred-ack-has-started-playing`.

The spec says that when `/play-canned/<id>` arrives while the deferred ack is
mid-playback, the ack is not stopped and the result WAV plays after the ack
completes. The first two clauses hold (the ack is not stopped;
`ack.fired_then_result_inside_window` is logged with `elapsed_ms`). The third
does not: `canned.play_canned_by_id` starts a new daemon thread at once
(`satellite/src/canned.py:185-191`), and nothing serialises it against the
ack. `_result_lock` (`satellite/src/audio_playback.py:71`) tracks only result
processes; the ack is played untracked. A slow-turn test shows the result
starting and ending while the ack is still held mid-play.

What someone hears: when the answer arrives in the second or so after "one
moment" starts, the two play on top of each other.

Build: make a canned result wait for an in-flight deferred ack to finish
before it starts. Do not stop the ack. Keep the existing log line. Check the
other result path (`/play` with a WAV body) and say in the report whether it
has the same overlap; fix it in the same unit only if it is the same few
lines.

Test surface: `satellite/tests/` (pytest), with the player stubbed so the ack
can be held mid-play; assert the result's start comes after the ack's end.
Needs a wakeword-image deploy to take effect.

## Unit 3 — satellite `/health` gives no reason when the orchestrator is unreachable

Scenario: `wake-word-loop/orchestrator-unreachable-is-reported-as-degradation-not-process-failure`.

The spec says the response includes an explanatory `reason` or an equivalent
degraded diagnostic. `satellite/src/health.py` sets `reason` only for a
stalled audio loop (`result["reason"] = "audio_loop_stalled"`, about line
100). In the unreachable case the except branch (about line 123) logs at
debug and leaves `orchestrator.reachable = false` with nothing else. The
other clauses hold (HTTP 200, `running`, `audio_loop_alive`).

Build: add a diagnostic for the unreachable case that does not collide with
`audio_loop_stalled` when both are true (for example
`orchestrator.error` with the exception class, or a `reason` list). Check
what reads `/health` first: `deploy/satellite/health-check.sh` and the
verification role parse this body, and their fixtures must still pass.

Test surface: `satellite/tests/` (pytest), orchestrator URL pointed at a
closed port.

## Unit 4 — `radiobox say` prints no result for a live-radio play

Scenario: `speech-understanding/text-utterance-drives-the-same-pipeline-over-say`.

The spec says the CLI prints `heard_text` and the playback result, the same
for `say` and `listen`. For `play_live_radio` it prints only
`Heard: play Radio 4`. `print_voice_result`
(`crates/radiobox-orchestrator/src/main.rs:451`) hands every tool but
`playback_control` to `print_play_result` (about `:425-449`), which prints
only when the result has `tier` and `title`, a non-empty `stream_url`, or
`playback_status == "ok"`. The live-radio result built at
`crates/radiobox-orchestrator/src/skills/bbc.rs:933-941` has none of these
(the resolver's `contracts/resolver/play/live-radio.json` carries no `tier`).
The other clauses hold: the `/say` body is `{text}`, `say` and `listen` give
the same tool and result apart from `heard_text`, and the tool name is not
printed.

Build: print the state and title (or station) for a play result that has
them, whatever the tier. Developer CLI only; nothing on the Pi changes.

Test surface: the lane's approach worked: the real router in dry-run behind a
recording middleware, then the real `radiobox say` and `radiobox listen`
binaries run against it (`crates/radiobox-orchestrator/tests/`).

## Comments

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic)

Unit 1 is done, and the retry finding about the geocoder outage is fixed too.

- When open-meteo answers HTTP 500, the persisted activation record now has outcome "error" and `error` "fetch_failed: <cause>". The error template is still spoken through Piper; Gemma is not asked for prose.
- Geocoder outage had the same gap. dispatch.rs passes the HTTP error chain to `geocode_failed_outcome` (new `http_error: Option<&str>` argument), which puts it in `result.error`. activation.rs has one helper, `service_failure` (fetch_failed, or geocode_failed carrying an `error`), used by `outcome_for_listen` and `error_for_listen`.
- "No such place" stays a success on purpose (answered turn, no `error` key, JSON unchanged). `gemma_error` left alone: spec.md:215 requires state "ok" for the templated fallback.
- Tests: tests/http_listen_weather_activation_buffer.rs::weather_open_meteo_500_speaks_template_and_records_fetch_failed_error (replaces the old "success" test; tagged, ledger row verified/mutation, removed from baseline.txt and SET-ASIDE.tsv) and ::weather_geocoder_503_records_error_outcome_naming_geocode_failed (red before, green after); unit tests in src/http/listen/activation_outcome_tests.rs: geocode_not_found_without_error_stays_success_with_no_error, ok_state_has_no_activation_error.
- Mutations (4, all red): remove geocode arm, remove "has an error" guard, remove fetch_failed arm. Gate: make test-local exit 0.
- Deferred: geocoder test not tagged to a scenario (spec silent on activation outcome); no spec delta added.
- Units 3, 4 remain after unit 2 (below).

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic)

Unit 2 is done. When a canned result arrives while a deferred ack is still playing, it now waits for the ack to finish before it starts. The ack is not stopped, and the `ack.fired_then_result_inside_window` log line is unchanged. The full local gate (`make test-local`) passed. The fix only reaches the Pi after a wakeword-image deploy, which is a human step.

- ack.py: module-level `_playing_ack_done` holds the done event of the playing ack; `_fire_deferred_ack` sets it and clears it in `finally`; `playing_ack_done()` reads without consuming.
- canned.py: `play_cue` and `play_canned_by_id` take optional `after=`; the playback thread waits at most 10 s (`_AFTER_WAIT_MAX_S`), then plays via the same path (epoch re-check still runs).
- http_server.py: `/play-canned/<id>` reads the playing-ack event before `cancel_pending_ack`, passes `after=` only when an ack is playing.
- Tests: new `test_canned_result_waits_for_the_playing_deferred_ack_to_finish` (satellite/tests/test_wakeword_cancel_ack_loopback_and_midplay.py), tagged with the scenario id. Reordered `test_slow_turn_fires_the_deferred_ack...` so the ack is released first and the result must start after it ends.
- Mutation: 1 mutation (remove the wait), both tests red. Gate: make test-local exit 0.
- Traceability: apply, promote --method mutation, scan --update-baseline; SET-ASIDE.tsv line 91 removed.
- Other result path: the satellite has no `/play` route (routes: /health, /chime/*, /cancel-ack, /play-canned/<id>); orchestrator `/play` goes to resolver/player for content. Grepped only.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic)

Unit 3 is done. When the orchestrator can't be reached, the satellite's /health now says why in a new nested field, `orchestrator.error`. It holds the exception class name (for example `ConnectionError`), or `HTTP <code>` when the orchestrator answers with a status other than 200. Nothing was renamed or removed, the 200/503 split is unchanged, and the top-level `reason` is still `audio_loop_stalled`, so the two diagnostics never collide.

- Tests (written first, failed with KeyError): satellite/tests/test_wake_word_loop_health_endpoint_states.py::test_unreachable_orchestrator_is_200_degraded_with_a_diagnostic[live_loop] (200, running, audio_loop_alive, reachable false, error ConnectionError) and [stalled_loop] (503, reason audio_loop_stalled plus orchestrator error); ::test_reachable_orchestrator_carries_no_error_diagnostic.
- deploy/satellite/health-check.sh reads orchestrator.reachable/base_url with .get, so the new field breaks no reader. The verification role's own files were not opened; covered only by health-check fixtures in make test-local.
- Traceability: tag on test, apply, promote --method mutation, scan --update-baseline; SET-ASIDE.tsv row deleted.
- Mutations (3, all red). Gate: make test-local exit 0.
- Deferred: reaches the Pi only after a wakeword-image deploy (human step). Unit 4 remains.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic)

Unit 4 is done and `make test-local` passes (EXIT=0). `radiobox say "play Radio 4"` and `radiobox listen <wav>` now both print `Playing: Radio 4` after the `Heard:` line. Before, they printed only `Heard: ...` for a live-radio play.

- Fix (`crates/radiobox-orchestrator/src/main.rs`, `print_play_result`): when the result has no string `tier`, print the capitalised state and the title, falling back to `station_id`. With a tier, "Resolved via" and "Stream:" print as before; `level3_cli` still passes.
- Test: `crates/radiobox-orchestrator/tests/speech_understanding_cli_text_utterance_same_pipeline.rs::say_and_listen_print_heard_text_and_the_live_radio_result_alike`. It runs the real `radiobox` binary for `say` and `listen` against the real router, a wiremock resolver serving `contract("play/live-radio")`, a tonic ASR stub and an Ollama stub. It failed on the old code.
- Mutations (2, all red): drop the new print; print only when a string tier is present.
- `dry_run` is off, not on, because dry-run never calls the resolver. `heard_text` differs by path (audio lowercases), so each stdout is checked against its own response's `heard_text`, ignoring case.
- Traceability: apply, promote --method mutation, scan --update-baseline; SET-ASIDE.tsv line removed; scan --gate passes. `make test-all` not run.
