# Ten minor defects: MCP Spotify errors and now-playing, activation records, ASR error text, verifier messages

Status: done (implemented 2026-11-22) — was: units 1-5 and 7 landed 2026-11-22; remaining: unit 6 — ready-for-agent (was: units 1-5 landed 2026-11-22; remaining: units 6-7 — ready-for-agent (was: units 1-4 landed 2026-11-22; remaining: units 5-7 — ready-for-agent (was: units 1-3 landed 2026-11-22; remaining: units 4-7 — ready-for-agent (was: units 1-2 landed 2026-11-22; remaining: units 3-7 — ready-for-agent; was: unit 1 landed 2026-11-22; remaining: units 2-7 — ready-for-agent (was: ready-for-agent 2026-11-22 — seven independent units covering ten scenarios, each specified; do one unit per iteration)))))
Priority: low (none changes what a listener hears)
Reported: 2026-11-22
Reporter: claude (spec-trace run 5, `.scratch/spec-traceability/runs/run5-infra-b/`)

In each unit the spec is already right and the code does not do it. Do not
edit `openspec/specs/` from this ticket. Evidence for each is in the
`verdicts.json` of the capability's chunk (rows with `"verdict": "defect"`).

For every unit: failing test first, mutation-test it, then tag the test with
the scenario ID(s) and record them with `python3 scripts/spec_trace.py apply`
and `promote --method mutation`
(`.scratch/spec-traceability/03-spec-trace-tool-interface.md`).

## Unit 1 — MCP `play_spotify` reports every Spotify failure as HTTP 500 `internal`

Scenarios (one cause):

- `mcp-tool-surface/spotify-web-api-is-unreachable` — wants HTTP 503, kind
  `spotify_unreachable`.
- `mcp-tool-surface/spotify-play-call-fails-with-a-non-401-5xx` — wants HTTP
  502, kind `spotify_play_failed`.
- `mcp-tool-surface/play-spotify-when-spotify-is-unauthorised-returns-a-typed-error`
  — wants HTTP 503, kind `spotify_unauthorised`.

`AppError` has no Spotify kinds, so the Spotify failures map to
`SkillFailureKind::Internal` (`crates/radiobox-orchestrator/src/skills/spotify/failure.rs:102`,
`:132`) and then to 500 `internal` (`src/http/errors.rs:144`, `:215`). An MCP
client or a monitor cannot tell a Spotify outage or a re-auth problem from an
orchestrator bug. The original change deferred this as a follow-up that was
never filed (`openspec/changes/archive/2026-05-15-add-spotify-playback/tasks.md`,
task 8.4). The spoken errors on the voice path are correct and must not
change.

## Unit 2 — MCP `now_playing` ignores the provider and keeps a stale title

Scenarios (one cause):

- `mcp-tool-surface/now-playing-reports-spotify-source-when-provider-is-spotify`
  — while Spotify plays, the response should say state `playing`, source
  `spotify` and the track title.
- `mcp-tool-surface/now-playing-reflects-an-idle-resolver-when-provider-is-bbc`
  — with the resolver idle, title and source should be null.

`GET /mcp/tools/now_playing` always reads the resolver's `/state` and merges
it onto remembered state (`crates/radiobox-orchestrator/src/http/status.rs:106`);
stop keeps the old title and source (`src/http/playback/mod.rs:603`). The voice
skill is provider-aware (`src/skills/now_playing.rs:109`); share its logic.

Related, do not decide here: the field names `media_time`/`duration` against
the spec's `position_s`/`duration_s` are parked
(`.scratch/spec-traceability/PARKED.md`). Ticket `04` fixes the same
provider-blindness for MCP pause, stop and resume; if it has landed, reuse
what it added.

## Unit 3 — re-ask captures are not written to the activations buffer

Scenario `activations-buffer/enabled-host-writes-a-record-per-listen`. In the
coalesce branch of `post_listen`
(`crates/radiobox-orchestrator/src/http/listen/mod.rs:528`)
`record_listen_activation` is passed `wav = None`, not `wav_for_record`, so
the turns where someone had to repeat themselves are missing their audio in
the buffer. Those are the turns replay and eval most want.

## Unit 4 — validation-failure activation records carry skill `monolithic`

Scenario `activations-buffer/validation-failure-record-carries-outcome-error-and-no-intent`.
`record_listen_activation` maps a `None` skill to `"monolithic"`
(`crates/radiobox-orchestrator/src/http/listen/activation.rs:87`), so the
records written for multipart validation failures (`endings.rs:53`) look like
pre-skills-router records. The intent should be absent.

## Unit 5 — the ASR server's bad-audio error does not say what format it wants

Scenario `asr-server/server-rejects-unsupported-audio-formats`.
`crates/radiobox-asr-server/src/lib.rs:193` returns `INVALID_ARGUMENT` with
"WAV header: <parser error>". The message should state the expected format:
16 kHz mono 16-bit PCM WAV.

## Unit 6 — the verifier's orchestrator probes fail without a log pointer

Scenario `orchestrator-packaging/verifier-fails-loudly-when-the-orchestrator-is-missing`.
`deploy/ansible/roles/verification/tasks/main.yml:339` and `:447` fail on a
bare `failed_when`, with no pointer to
`journalctl -u radiobox-orchestrator.service -n 50`. The hint was lost in the
verify split (`8e70a51f`). This is the same change as ticket `20` unit 7 for
the resolver; do them together if neither has landed.

## Unit 7 — the verifier says nothing on a guest with no audio device

Scenario `tts-packaging/verifier-passes-on-null-audio-guest`. Probe Z6 in the
verification role (`deploy/ansible/roles/verification/tasks/main.yml:621`) has
only `alsa` and `pipewire` branches. On a null-audio guest it prints no Z6
line; it should report that no audio backend is present and audible
validation was skipped. `deploy/satellite/verify.sh:438` has the old wording.

Units 6 and 7 touch deployment files: test them the way the existing
verification tests do (`deploy/TESTING.md`), and never run a playbook against
the Pi or the NAS.

## Comments

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 1 landed. MCP `play_spotify` now returns typed errors: unauthorised -> 503 `spotify_unauthorised`; Web API unreachable -> 503 `spotify_unreachable`; play-call 5xx -> 502 `spotify_play_failed`. Voice path speech unchanged.

- Added `SpotifyUnauthorised`/`SpotifyUnreachable`/`SpotifyPlayFailed` to `SkillFailureKind` and `AppError`; new `SpotifyError::PlayFailed {status, body}` from the play step of `play_context` only; `map_spotify_error_ctx` and the early degraded/no-device exits remap kinds.
- Tests added (all in `crates/radiobox-orchestrator/tests/mcp_spotify_contract.rs`): `play_spotify_degraded_client_returns_503_spotify_unauthorised`, `play_spotify_api_unreachable_returns_503_spotify_unreachable`, `play_spotify_play_call_5xx_returns_502_spotify_play_failed`. `spotify_bare_play_tests.rs` resume-check 5xx test now expects `SpotifyUnreachable` (message unchanged).
- Mutation: 3 mutations inside the diff, all red then green on restore.
- Traceability: 3 scenarios linked, left baseline; `scan --gate` clean.
- Gate: `make test-local` EXIT=0. `make test-all` not run. Pre-existing rustfmt diff in `turn_decision_tests.rs` untouched.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 2 landed. MCP `now_playing` is provider-aware and clears a stale title when idle. On Spotify failure it returns a typed error, not `{ok:true,state:idle}`.

- `skills/now_playing.rs`: shared `spotify_now_playing(&ServerState)` returns `Result<Value, SpotifyError>`; degraded -> `Err(Degraded)`; 204/no item -> Ok idle `{state:idle, source:spotify}`. Voice path still speaks "Nothing is playing." (WARN log); voice behaviour unchanged.
- `http/status.rs`: with provider Spotify, errors map via `now_playing_spotify_error`: degraded -> 503 `spotify_unauthorised`; unreachable/transfer-failed -> 503 `spotify_unreachable`; other 4xx -> 502 `spotify_play_failed` (kind reused from unit 1; the name says "play" for a read, renaming is a separate decision). BBC branch takes title/source from the resolver only, so an idle resolver clears a stale title.
- Tests (`mcp_spotify_contract.rs`): `now_playing_reports_spotify_source_when_provider_is_spotify`, `now_playing_reflects_an_idle_resolver_when_provider_is_bbc`, `now_playing_spotify_degraded_returns_503_spotify_unauthorised`, `now_playing_spotify_api_5xx_returns_503_spotify_unreachable`, `now_playing_spotify_api_4xx_returns_502_spotify_play_failed`, `now_playing_spotify_204_is_idle_not_an_error`; plus `now_playing.rs::tests::voice_now_playing_on_degraded_spotify_speaks_idle`.
- Mutation: 7 mutations inside the diff, all red.
- Traceability: scenarios linked, baseline rows removed; `scan --gate` clean.
- Gate: `make test-local` EXIT=0. `make test-all` not run.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 3 landed. A coalesced re-ask now writes its activation record, with the audio. The coalesce branch of `post_listen` passed `None` as the wav to `record_listen_activation`, which returns early without a wav, so a coalesced turn wrote no record at all. It now passes `wav_for_record`.

- Test added: `crates/radiobox-orchestrator/tests/http_listen_turn_endings.rs::coalesced_reask_writes_an_activation_record_with_audio` (body `{"coalesced": true}`, one stem, json record outcome "success", `.wav` equal to the request bytes). Red before the fix ("activation record never written").
- Mutation: 1 mutation inside the diff (`None` restored), red. Promoted with `--method mutation`; scenario removed from baseline.
- Gate: `make test-local` exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 4 landed. When a /listen request fails multipart validation, its activation record now has `intent.skill: null` instead of "monolithic", along with via "none", null command and args, outcome "error" and a non-empty error. `IntentInfo.skill` is now `Option<String>`, and `record_listen_activation` maps it with `skill.map(str::to_string)` instead of `unwrap_or("monolithic")`. Every other caller passes `Some(..)`, so the success path writes the same output as before. The read and replay side still accepts "monolithic"; the activations.rs pre-S2 fixture now uses `Some("monolithic")`.

- Test added: `crates/radiobox-orchestrator/tests/http_listen_activation_buffer.rs::validation_failure_record_has_null_skill_and_error_outcome`, written first, red on "monolithic". Tagged, linked with `spec_trace apply`, promoted with `--method mutation`, removed from baseline with `scan --update-baseline`.
- Mutation: 1 mutation inside the diff, red.
- Gate: `make test-local` exit 0. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 5 landed. Non-WAV bytes still return INVALID_ARGUMENT, but the message now starts "expected 16 kHz mono 16-bit PCM WAV; WAV header: <parser error>". Wrong sample rate, channel count and bit depth rejections are unchanged.

- Test added (written first, red on old code): `crates/radiobox-asr-server/src/lib.rs::tests::malformed_header_status_names_expected_format`. Tagged, linked with `spec_trace apply`, promoted with `--method mutation`, removed from baseline.
- Mutation: 1 mutation inside the diff, red (the red on old code is the evidence; no separate pass).
- Gate: `make test-local` exit 0; `make test-all` not run. Nothing deferred.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic)

Unit 7 landed (tts-packaging/verifier-passes-on-null-audio-guest). Both critic findings fixed.

- verify.sh Z7: `run_piper_speak_probe` fails on a failed smoke first; on success it reads RADIOBOX_TTS_AUDIO_OUT via `read_remote_env_value` and, when `null`, passes with "audible validation was skipped because no ALSA backend is present (RADIOBOX_TTS_AUDIO_OUT=null)". Read happens after the invasive gate. Stub added to scripts/tests/test_pipewire_stall_probe.sh.
- Role Z6: null-backend debug task kept; role test requires exactly one Z6 task per backend and no skip wording on alsa/pipewire.
- Tests: deploy/_lib/tests/test_verify_invasive_flag.py::PiperSpeakNullAudioTests (3 tests); deploy/_lib/tests/test_verify_state_behaviour_split.py::Z6NullAudioBackendTests (rewritten).
- Mutation: 4 by hand, all caught. Traceability: linked to both tests, promoted by mutation, off baseline; `scan --gate` clean.
- Gate: `make test-local` exit 0. No playbook or deploy run. Unit 6 outstanding.

### 2026-11-22 (scratch-loop, opus-implementer + adversarial-critic) — unit 6 landed

Done together with ticket 20 unit 7: the orchestrator service-active assert and Probe M (Quadlet Image= refs) now print `journalctl -u radiobox-orchestrator.service -n 50 --no-pager` and `podman logs radiobox-orchestrator`. See the 20 comment of the same date for tests, mutation and gate. Not run against a real host (`make verify-vm`).
