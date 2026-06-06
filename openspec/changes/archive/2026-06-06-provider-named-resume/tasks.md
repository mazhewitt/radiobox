## 1. Resolver capability probe (resolve D5 open question)

- [x] 1.1 Confirm whether resolver `/state` (or a `/seek` precheck) exposes a behind-live offset / programme start usable to compute broadcast clock-time; note the field. If absent, decide: add a small additive field vs ship station-only phrasing.
  - **Finding:** No additive resolver field needed. `/state` already returns `mediaTime`, `duration`, and `stationId` (`resolver/src/playback.ts` `PlaybackState`; passed through untyped by `resolve::state::playback_state`). For BBC live (shim model) `behind_live = duration − mediaTime` and `broadcast_time = now − behind_live`. Ship full time-aware phrasing; degrade to station-only when `mediaTime`/`duration` are absent or the math is nonsensical (live edge / negative).

## 2. Per-provider memory (state)

- [x] 2.1 Add `LastBbc { kind: Live|OnDemand, station_or_title, cursor: Option<Cursor> }` and `LastSpotify { uri, kind, name, position_ms: Option<u64> }` types
- [x] 2.2 Add `last_bbc` / `last_spotify` fields to `ServerState` (in-memory, non-persisted, `None` at boot)
- [x] 2.3 Record `last_bbc` on BBC play success in `skills/bbc.rs` (live + on-demand paths)
- [x] 2.4 Record `last_spotify` on `play_spotify` success in `skills/spotify.rs`
- [x] 2.5 Unit tests: each play path populates the right memory; boot leaves both `None`

## 3. Recognition / routing

- [x] 3.1 Add `PlaybackAction::ResumeProvider(Provider)` variant + `playback_action_name` arm
- [x] 3.2 Add anchored patterns `^resume (?:the )?bbc$`, `^resume (?:the )?radio$`, `^resume spotify$` to `PLAYBACK_PATTERNS`
- [x] 3.3 Regex tests: BBC phrasings → `ResumeProvider(Bbc)`; "resume spotify" → `ResumeProvider(Spotify)`; bare "resume" stays `Resume`; jarvis-prefixed claims; "resume spotify" no longer reaches `play_spotify`

## 4. Resume dispatch

- [x] 4.1 New `dispatch_resume_provider` in `skills/playback_control/` branching on target provider
- [x] 4.2 BBC: warm probe via resolver `/state` → `unpause`; cold → `play(last_bbc)` + `/seek` to cursor; `None` → spoken "there's nothing playing on the BBC right now"
- [x] 4.3 Spotify: warm `resume()`; on `NoActiveSession` → replay `last_spotify` context + seek `position_ms`; `None` → spoken "there's nothing playing on Spotify right now"
- [x] 4.4 On success set `current_provider = P` and call `note_provider_playing(P)`
- [x] 4.5 Tests: warm-unpause keeps position; cold replay seeks to cursor; never-played → spoken error (no playback); provider switch asserted

## 5. Confirmation (title/time-aware)

- [x] 5.1 Compute broadcast clock-time from behind-live offset (per task 1.1) and render to spoken words via existing number-to-words helper; degrade to station-only when offset unavailable
- [x] 5.2 Confirmation selection: live+cursor → "Resuming {station} from {time}"; on-demand → "Resuming {title}"; live+no-cursor → "Resuming {station}"
- [x] 5.3 Tests for all three confirmation variants

## 6. MCP / text-path parity

- [x] 6.1 Wire `ResumeProvider` through `http/playback.rs` (MCP envelope) reusing the dispatch
- [x] 6.2 Defensively pause the other provider before resuming on the MCP/text path (no listen window)
- [x] 6.3 MCP tests: envelope shapes + defensive-pause behaviour

## 7. Spec sync + validation

- [x] 7.1 `openspec validate provider-named-resume --strict` passes
- [x] 7.2 `make test-local` green; then `make test-all` (UTM) before marking done
  - `make test-local` green (cargo workspace + resolver vitest + python + xvf gate, exit 0). `make test-all` (UTM e2e deploy) NOT yet run — needs the UTM guest; run before merge.
- [ ] 7.3 Manual check on UTM/Pi: "resume the bbc" / "resume spotify" across warm, cold, and never-played states
  - **Verify especially the live broadcast-time phrasing** ("Resuming BBC Radio 4 from four forty-four pm"): the clock-time is computed from `/state` `duration − mediaTime` and may drift on a *paused* live stream after a long Spotify excursion (the shim's frozen `duration` doesn't track wall-clock). Confirm the announced time matches reality; if it drifts, tighten to station-only for the long-excursion case.
