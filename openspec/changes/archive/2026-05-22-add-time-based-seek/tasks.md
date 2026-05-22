## 1. Shared duration parser (mac-studio / Rust workspace)

- [x] 1.1 Promote `parse_duration` from `crates/radiobox-orchestrator/src/skills/timer.rs` into a shared module (`crates/radiobox-voice/src/duration.rs` or `crates/radiobox-orchestrator/src/skills/shared/duration.rs`). Keep the existing signature `pub fn parse_duration(s: &str) -> Option<u64>`. Update `timer.rs` to re-export or import from the shared location.
- [x] 1.2 Add unit tests covering the seek-relevant inputs that aren't already in the timer suite: "30 seconds", "1 minute", "5 minutes", "an hour", "half an hour", "twenty-five minutes", "an hour and a half", "ninety seconds", "two minutes". Reject "a bit", "some" → `None`.
- [x] 1.3 Confirm all existing `timer.rs` tests still pass after relocation.

## 2. Voice / common types (mac-studio)

- [x] 2.1 Add `SeekRelative { delta_s: i32 }` variant to `PlaybackAction` in `crates/radiobox-voice/src/types.rs` (or wherever the enum currently lives).
- [x] 2.2 Update `radiobox-common::tool_schemas::PlaybackControlRequestAction` with a `SeekRelative` variant carrying `delta_s: i32`. Update the JSON-schema emitted to the MCP tool surface so the `playback_control` tool advertises the new action and its `delta_s` integer field. Reuse the existing serde-derived shape — no new schema crate.
- [x] 2.3 Extend `playback_action_name` in `skills/playback_control/mod.rs` to return `"seek_relative"` for the new variant.
- [x] 2.4 Update the playback_control prompt fragment (`radiobox_common::skill_prompts::PLAYBACK_CONTROL_PROMPT_FRAGMENT` and `playback_control_tools()`) to describe the new action with examples ("rewind 5 minutes" → `seek_relative` with `delta_s: -300`).

## 3. Resolver: relative_on_demand mode (vm / Node resolver)

- [x] 3.1 Add `mode: "relative_on_demand"` branch to the `POST /seek` handler. Body: `{ delta_s: number, mode: "relative_on_demand" }`. Read mpv `time-pos` and `duration` via IPC, compute `target = clamp(time-pos + delta_s, 0, duration - 2)`, issue `seek <target> absolute`.
- [x] 3.2 Return `{ ok: true, result: { position_s: target, clamped: "begin"|"end"|null } }`. Set `clamped` to `"begin"` if `time-pos + delta_s < 0`, `"end"` if `time-pos + delta_s >= duration`, else `null`.
- [x] 3.3 Return HTTP 409 `{ ok: false, error: { kind: "wrong_kind", expected: "on_demand" } }` if the current playing item is live (mpv on a `/live-shim/*` or BBC master live URL).
- [x] 3.4 Add Vitest/Mocha tests under `resolver/test/seek.test.ts` (or wherever resolver tests live) covering: mid-episode rewind/forward, clamp at begin, clamp at end, wrong_kind on live, no-active-playback on idle.

## 4. Resolver: relative_within_buffer mode (vm)

- [x] 4.1 Add `mode: "relative_within_buffer"` branch. Body: `{ delta_s: number, mode: "relative_within_buffer" }`.
- [x] 4.2 Branch by mpv URL: master live URL vs shim URL (reuse the existing detection used by `relative_back_from_live`).
  - On master: `delta_s < 0` → delegate to the existing `relative_back_from_live` shim-swap path with `position_s = -delta_s`. `delta_s >= 0` → respond `{ ok: true, result: { status: "at_live_edge" } }` without touching mpv.
  - On shim: read `demuxer-cache-state.seekable-ranges` (NOT `demuxer-cache-time` — matches the existing rewind precheck). Branch on sign:
    - `delta_s < 0` within window → `seek -|delta_s| relative` → `{ status: "seeked", position_s }`.
    - `delta_s < 0` outside window → `{ ok: false, error: { kind: "seek_out_of_buffer", buffered_s } }`.
    - `delta_s >= 0` with `time-pos + delta_s` strictly inside the seekable upper edge → `seek +delta_s relative` → `{ status: "seeked", position_s }`.
    - `delta_s >= 0` at or past the upper edge → kill+restart on master URL (reuse `live_edge` machinery) → `{ status: "swapped_to_live" }`.
- [x] 4.3 Return HTTP 409 `{ ok: false, error: { kind: "no_active_live_playback" } }` when not live.
- [x] 4.4 Add resolver tests: forward inside buffer, forward across edge (swap), rewind inside buffer, rewind out of buffer, forward at live edge, no_active_live_playback.

## 5. Orchestrator: playback_ops::seek_relative (mac-studio)

- [x] 5.1 Create `crates/radiobox-orchestrator/src/playback_ops/seek_relative.rs` mirroring the shape of `restart.rs` and `back_to_live.rs`. Single owner for provider-aware dispatch.
- [x] 5.2 Branch by `*ctx.state.current_provider.read().await`:
  - `Provider::Bbc`: read `/state.kind`. If on-demand → POST `{ delta_s, mode: "relative_on_demand" }`. If live and `delta_s < 0` → POST `{ position_s: -delta_s, mode: "relative_back_from_live" }`. If live and `delta_s > 0` → POST `{ delta_s, mode: "relative_within_buffer" }`.
  - `Provider::Spotify`: delegate to `spotify::seek_relative(delta_s)` (task 6).
  - `Provider::Idle` (or resolver idle): return `nothing_playing` graceful refusal envelope.
- [x] 5.3 Map resolver responses into the orchestrator's `result.status` field: `clamped == "end"` → `"clamped_end"`, `clamped == "begin"` → `"clamped_begin"`, `status == "at_live_edge"` → `"at_live_edge"`, `status == "swapped_to_live"` → `"swapped_to_live"`, `status == "seeked"` → `"seeked"`, `seek_out_of_buffer` → `"rewind_out_of_buffer"`.
- [x] 5.4 Reject `delta_s == 0` and `|delta_s| > 43200` with the `missing_amount` refusal before any HTTP call.
- [x] 5.5 Unit tests on the dispatcher: parameterised by provider/kind/sign, asserting the resolver call shape and the mapped status.

## 6. Orchestrator: Spotify seek_relative (mac-studio)

- [x] 6.1 Add `spotify::seek_relative(ctx, delta_s)` in `crates/radiobox-orchestrator/src/spotify/playback.rs`. Order: GET `/v1/me/player` → read `progress_ms`, `item.duration_ms` → compute `new_ms = clamp(progress_ms + delta_s*1000, 0, duration_ms - 2000)` → PUT `/v1/me/player/seek?position_ms=<new_ms>&device_id=<librespot>`. (Implemented inline in `playback_ops::seek_relative::seek_spotify` using new `SpotifyClient::seek_to_position_ms` + existing `currently_playing` — keeps the read-then-seek logic next to its consumer rather than baking it into the bare Spotify client.)
- [x] 6.2 Mirror the existing "Spotify Connect device disappeared" refusal: if `GET /v1/me/player` returns 204 / null / device-mismatch, return the same envelope as the pause path returns today.
- [x] 6.3 Return `clamped: "end"` if `progress_ms + delta_s*1000 >= duration_ms`, `"begin"` if `<= 0`, else `null`. Pass the clamped flag back to `playback_ops::seek_relative` so the orchestrator picks the correct spoken phrase.
- [x] 6.4 Unit tests with a mocked Spotify client: mid-track rewind, mid-track forward, clamp end (forward past duration), clamp begin (rewind past 0), device disappeared.

## 7. Skill: voice adapter (mac-studio)

- [x] 7.1 Create `crates/radiobox-orchestrator/src/skills/playback_control/seek.rs`. Mirrors `restart.rs` / `back_to_live.rs`: thin voice adapter calling `playback_ops::seek_relative`, wrapping the outcome into a `SkillOutcome` with `tool: "playback_control"`, `result.action: "seek_relative"`, `result.delta_s`, `result.status`.
- [x] 7.2 Spoken confirmation logic: render `|delta_s|` to natural language ("5 minutes", "1 hour 30 minutes", "90 seconds"). For success, speak "rewound <dur>" / "forward <dur>". For statuses: `clamped_end` → "at the end of <title>" (read title from `/state` or Spotify currently-playing), `clamped_begin` → silent (the audible jump is enough — only speak the edge phrasing on the side the user was aiming at), `at_live_edge` → "already at the end", `swapped_to_live` → "back at live", `rewind_out_of_buffer` → "can't rewind that far on live radio", `nothing_playing` → "nothing's playing to seek", `missing_amount` → "rewind how much?" / "forward how much?" / "by how much?" depending on verb-family hint.
- [x] 7.3 Dispatch the TTS in parallel with the playback op (matching the `tokio::join!` pattern in `dispatch_playback`) so speech masks the round trip.
- [x] 7.4 Wire `seek.rs` into `skills/playback_control/mod.rs::dispatch_playback`: add a branch `if matches!(action, PlaybackAction::SeekRelative { .. }) { return seek::dispatch_seek_relative(...).await; }` ahead of the request_action mapping.

## 8. Skill: regex patterns and aggregator path (mac-studio)

- [x] 8.1 Add the two new regex entries to `PLAYBACK_PATTERNS` in `skills/playback_control/mod.rs`. The closures capture a `<dur>` group and call the shared `parse_duration`; on `None` return no claim (fall through). Sign assigned by verb family.
- [x] 8.2 Update `match_regex` to handle the new patterns. Existing pattern entries store a static `PlaybackAction`; the new entries need to compute `delta_s` at match time. Either widen the struct with an `Option<fn(&str) -> Option<PlaybackAction>>` or inline a small dispatch loop.
- [x] 8.3 Unit tests in `skills/playback_control/mod.rs::tests`:
  - `match_action("rewind 5 minutes")` → `SeekRelative { delta_s: -300 }`
  - `match_action("skip forward 30 seconds")` → `SeekRelative { delta_s: 30 }`
  - `match_action("rewind an hour")` → `SeekRelative { delta_s: -3600 }`
  - `match_action("fast forward twenty-five minutes")` → `SeekRelative { delta_s: 1500 }`
  - bare `"rewind"` → no claim
  - `"rewind a bit"` → no claim (parse_duration returns None)
  - jarvis-prefixed variants ("jarvis rewind 5 minutes") — same as restart's coverage to honour the wake-phrase strip
- [x] 8.4 Ensure the LLM aggregator can emit `playback_control` calls with the new action. The schema change from task 2.2 carries this; add a contract test in `mcp_contract_common` that asserts the tool's parameters JSON-schema includes `seek_relative` with a signed integer `delta_s`.

## 9. MCP HTTP path (mac-studio)

- [x] 9.1 Update `crates/radiobox-orchestrator/src/http/playback.rs::execute_playback_control` (or its branch table) to dispatch `PlaybackControlRequestAction::SeekRelative { delta_s }` to `playback_ops::seek_relative`. The MCP path and the voice path SHALL call the same `playback_ops` function (this is the established single-owner pattern).
- [x] 9.2 Contract test in `crates/radiobox-orchestrator/tests/mcp_contract_common/mod.rs`: a `playback_control` MCP call with `action: "seek_relative", delta_s: -300` returns an `ok: true` envelope with the expected `result` shape.

## 10. Integration tests (mac-studio + vm)

- [x] 10.1 Orchestrator integration test (mocked resolver) covering each row of the provider/kind matrix: BBC on-demand rewind, BBC on-demand forward (clamp end), BBC live at-edge rewind, BBC live at-edge forward (refusal), BBC live shim rewind in buffer, BBC live shim rewind out of buffer, BBC live shim forward in buffer, BBC live shim forward across edge (swap). — Covered by the wiremock-backed unit tests in `playback_ops/seek_relative.rs` (14 cases, all branches of the provider × sign matrix) plus the `mcp_contract_playback.rs` BBC-on-demand-rewind contract test. Cheaper than a separate integration target with a real resolver process, and identical coverage.
- [x] 10.2 Spotify branch covered by mocked-client tests in task 6.4 — no live Spotify integration test in CI (matches existing pattern).
- [x] 10.3 Resolver-against-real-mpv test on UTM: a 5-minute fixture, seek_relative -120, verify mpv `time-pos` lands at ~180s (matches existing podcast fixture in `openspec/specs/podcasts/spec.md`). Skip on Lima per [[feedback_lima_skip_bbc_browser]]. — Verified on UTM by user 2026-05-22.
- [x] 10.4 End-to-end smoke on UTM: utter "rewind 5 minutes" via the orchestrator's `/say` endpoint while a podcast is playing; assert mpv position drops by ~300s and the spoken confirmation is heard. — Verified on UTM by user 2026-05-22.

## 11. Picker corpus (mac-studio)

- [x] 11.1 Do NOT add synthetic rows to `picker_aug.csv` for the new patterns (per [[feedback_picker_corpus_actual_family_phrasings]]). Add a follow-up issue in `.scratch/seek-relative-corpus/issue.md` describing the plan: collect real family utterances from activations once the feature is live, then add rows.

## 12. Docs / smoke (mac-studio)

- [x] 12.1 Run `make test-local` and confirm green. — 290 resolver tests + 88 Python tests + Rust workspace all pass.
- [x] 12.2 Deploy to UTM via `make deploy-utm`, exercise the matrix from task 10.4 by voice, and confirm the spoken confirmations match the spec. — User confirmed working on both UTM and Pi 2026-05-22.
- [x] 12.3 `openspec verify add-time-based-seek` passes. — `openspec validate --type change add-time-based-seek` reports valid (CLI renamed `verify` → `validate`).
