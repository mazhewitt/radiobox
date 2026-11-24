# Five minor defects found while writing the missing tests (lanes run 1)

Status: done (implemented 2026-11-24) — was: ready-for-agent (units 1-4 landed 2026-11-24; remaining: unit 5 — was: ready-for-agent (units 1-3 landed 2026-11-24; remaining: units 4-5 — was: ready-for-agent (units 1-2 landed 2026-11-24; remaining: units 3-5 — was: ready-for-agent (2026-11-23 — five independent units, each specified and offline-verifiable; do one per iteration))
Priority: low
Reported: 2026-11-23
Reporter: claude (test-gap lanes run 1, workflow run `wf_ac7b5470-5d5`; evidence per scenario in `.scratch/spec-traceability/SET-ASIDE.tsv`)

In each unit the spec is right and the code does not do it: an honest test
was red on unchanged code. Do not edit `openspec/specs/` from this ticket.

For every unit: failing test first, mutation-test it, tag the test with the
scenario id, record it with `python3 scripts/spec_trace.py apply` and
`promote --method mutation`, and remove the scenario's line from
`SET-ASIDE.tsv`.

## Unit 1 — an empty canned-phrase manifest logs no startup warning

Scenario: `wake-word-loop/empty-manifest-returns-503`.

The spec says a manifest that is missing **or empty** is logged at WARN at
startup. `satellite/src/canned.py:43-52` (`_load_manifest_views`) warns on a
missing or unreadable file only; a present, empty `manifest.toml` parses to
`{}` silently. The 503 `manifest_empty` response is already right
(`satellite/src/http_server.py:152`).

## Unit 2 — with the VPN down, a known-episode play speaks the generic error

Scenario: `content-resolution/vpn-is-not-available-on-demand-is-refused`.

The spec says the refusal names what degraded mode can still play, and is
distinct from the generic "cannot reach playback" phrase. `skills/bbc.rs:876`
does that. The known-episode path does not:
`skills/bbc_step.rs:222` (`play_known_episode`, used by the answer turn at
`bbc_window.rs:172` and by next/previous at `bbc_step.rs:146`, `:170`) converts
the error without speaking first, `app_error_to_skill_failure`
(`http/errors.rs:203`) collapses `GeoBlocked` into `ResolverUnreachable`, and
the listener hears "Sorry, I cannot reach playback right now."

## Unit 3 — "what's playing" with Spotify idle says "Playback is idle"

Scenario: `playback/now-playing-still-speaks-when-spotify-is-idle`.

The spec says the spoken text is "Nothing is playing." When Spotify answers
204, or 200 with no item, `dispatch_spotify_now_playing`
(`skills/now_playing.rs:174-183`) speaks the generic template, which gives
"Playback is idle". "Nothing is playing." is spoken only on the error path
(`now_playing.rs:159`, `:266`). Since ticket 17 the same text is sent to
WhatsApp as `reply_text`, so fix both together.

## Unit 4 — an MCP error envelope can carry the resolver's internal URL

Scenario: `content-resolution-service/resolve-does-not-appear-in-the-orchestrator-s-mcp-envelope`.

The spec says no string in any MCP envelope references `/resolve`. With the
resolver unreachable, `list_episodes` answers 503 with the message
`error sending request for url (http://127.0.0.1:.../resolve/candidates)`:
`resolve/candidates.rs:37` (and `:98-105`, `:153-160`) puts reqwest's error
text, URL included, into `ResolverUnreachable`. Strip the URL
(`reqwest::Error::without_url`) wherever a transport error becomes a message.
The success envelopes of all seven tools are already clean.

## Unit 5 — orchestrator tests still hand-type `/play/chosen` bodies

Scenario: `content-resolution-service/the-orchestrator-s-stubs-replay-the-resolver-s-own-bodies`.

`crates/radiobox-orchestrator/src/resolve/candidates.rs:194-196`
(`playing_body()`, used at `:211`) and `:315-321` stub `/play/chosen` with
inline `json!` bodies. Move them to
`resolve::contracts::contract("play-chosen/tier1-by-pid")` and add a guard test
that fails when a `/play/chosen` stub is not built from a contract. Tests only.

## Comments

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — Unit 1 landed

- Fix: `_load_manifest_views` (`satellite/src/canned.py`) now logs `canned manifest empty at <path>; ack disabled` (WARN, `radiobox.wakeword`) when the parsed manifest is empty and returns `({}, {})`; docstring updated. 503 path and non-empty loading unchanged.
- Test: `satellite/tests/test_wakeword_canned.py::test_load_manifest_views_warns_on_empty_manifest` (empty file; whitespace+comment file), asserts empty result and exactly two WARNINGs naming the path and "empty". Red before the fix.
- Mutation: 1 mutation inside the diff, all red.
- Traceability: tagged `wake-word-loop/empty-manifest-returns-503`; apply + promote --method mutation; baseline updated; SET-ASIDE row removed. Link covers the WARN half only; the 503 half stays covered by `test_play_canned_empty_manifest_returns_503` (no link of its own).
- Gate: `make test-local` exit 0. No spec or contract changes. Deferred: units 2-5.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — Unit 2 landed

- Fix: `play_known_episode` with a resolver `vpn_unavailable` now speaks "Sorry, the UK connection is down, so I can only play live radio and podcasts." once and marks the failure as already spoken (`speak_error_on_failure=false`, `existing_error_tts` set). Shared helper `spoken_play_failure(ctx, AppError)` used by bbc.rs and `bbc_step::play_known_episode` (covers answer turn and next/previous). `http/errors.rs` unchanged.
- Contract: new case `errors/vpn_unavailable` (resolver contract test, regenerated, registered in `resolve/contracts.rs`).
- Test: `skills::bbc::tests::known_episode_vpn_unavailable::a_vpn_down_step_speaks_what_degraded_mode_can_still_play` (wiremock resolver + Piper; one /speak, right phrase, no "cannot reach playback", flagged spoken). Red before the fix. Mutation: 2 mutations inside the diff, all red.
- Traceability: tagged, apply + promote --method mutation, baseline updated, SET-ASIDE row removed.
- Gate: `make test-local` exit 0 (one unrelated timing flake on first run, passed alone and on re-run). Deferred: units 3-5.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — Unit 3 landed

- Fix: when Spotify is the provider and nothing is playing (204, or 200 with item:null), the voice now-playing turn speaks "Nothing is playing." instead of "Playback is idle"; the same text goes into `reply_text` (WhatsApp). `dispatch_spotify_now_playing` uses new const `SPOTIFY_IDLE_TEXT` for TTS and `reply_text`; the error path and `attach_idle_confirmation` share it. Other states still use `now_playing_confirmation_text`; MCP route untouched.
- Tests (`crates/radiobox-orchestrator/tests/playback_now_playing_spotify.rs`): `voice_now_playing_with_spotify_204_speaks_nothing_is_playing`, `voice_now_playing_with_spotify_itemless_200_speaks_nothing_is_playing`. Red before the fix (Piper got "Playback is idle"). Mutation: 2 mutations inside the diff, all red. No direct `reply_text` assertion; coverage rests on one variable feeding both.
- Traceability: tagged, apply + promote --method mutation, baseline updated, SET-ASIDE row removed.
- Gate: `make test-local` exit 0. Nothing deployed. Deferred: units 4-5.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — Unit 4 landed

- Fix: added `ResolverError::transport(e: reqwest::Error)` in `resolve/errors.rs` (builds `ResolverUnreachable(e.without_url().to_string())`); all 18 reqwest send-error mappings in `resolve/` (candidates, episodes incl. retry path, play, playback, state, zone, schedule, host_volume, volume) use it. `vm_client` build-error mappings left alone (no URL). Error kind, 503 status and envelope shape unchanged. No contracts or specs touched.
- Test: `crates/radiobox-orchestrator/tests/mcp_contract_list_episodes.rs::list_episodes_with_resolver_down_503_message_names_no_resolve_path` (targets http://127.0.0.1:1; a dropped wiremock server is pooled and still answers). Red before the fix.
- Mutation: 1 mutation inside the diff (helper reverted to `e.to_string()`), all red.
- Traceability: tagged, apply + promote --method mutation; baseline updated; SET-ASIDE row removed.
- Gate: `make test-local` exit 0. Deferred: unit 5.

### 2026-11-24 (scratch-loop, opus-implementer + adversarial-critic) — unit 5 landed, issue done

- candidates.rs and the two e2e test files no longer hand-type /play/chosen bodies: http_listen_follow_up.rs returns `contract("play-chosen/tier1-by-pid").with_field("title", title)`; level4_http_e2e.rs returns `contract("play-chosen/tier3")...` for success and `contract("errors/unknown_entity")` for the 404.
- New guard `crates/radiobox-orchestrator/tests/contract_stub_guard.rs` fails any test stub answering /play/chosen with an inline `json!({`. Critic finding fixed: it now covers wiremock `path("/play/chosen")` mocks, axum `.route(...)` stubs (bracket-matched), `"/play/chosen" =>` match arms and `for route in [...]` loops; plain mentions are ignored; line number fixed for a match on its own line.
- Tests added: `the_scanner_flags_an_axum_route_with_a_hand_typed_body`, `the_scanner_flags_a_match_arm_and_a_route_loop_with_a_hand_typed_body`.
- Mutation: 3 mutations inside the diff, all red; widened guard went red on exactly level4_http_e2e.rs:559 and http_listen_follow_up.rs:881 before those were fixed.
- Ledger row stays verified/mutation; baseline and SET-ASIDE updated. `spec_trace.py scan --gate`: 0 suspect/dangling/orphan. `make test-local` exit 0.
- Critic findings rebutted: none. Deferred: none.
