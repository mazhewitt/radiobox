## 1. Resolver: extend POST /volume/host with absolute_percent (vm)

- [x] 1.1 In `resolver/src/hostVolume.ts`, add a sibling to the relative path that accepts `absolutePercent: number`, validates `[0, 100]` (clamp + report `clamped`), shells `amixer sset Master <N>%`, and returns `{ volumePercent, clamped }` matching the existing relative shape.
- [x] 1.2 In the `/volume/host` route handler, parse the body as a discriminated union: branch on which of `delta_percent` / `absolute_percent` is present; reject "both" and "neither" with HTTP 400 + error envelope.
- [x] 1.3 Unit-test `hostVolume.ts` absolute path: happy 70%, clamp to 0, clamp to 100, amixer-failure → throws.
- [x] 1.4 Route-test `/volume/host`: absolute_percent 70 happy, absolute_percent 150 clamps, both fields → 400, neither field → 400, existing delta_percent paths still pass.

## 2. Orchestrator: client + playback_ops entry (mac-studio)

- [x] 2.1 In `crates/radiobox-orchestrator/src/resolve/host_volume.rs`, add an `AbsolutePercent` variant (or a second function `host_volume_absolute(state, percent: u8)`) that POSTs `{ "absolute_percent": <percent> }` and parses the same `{ volume_percent, clamped }` response.
- [x] 2.2 In `crates/radiobox-orchestrator/src/playback_ops/volume.rs`, add `pub async fn volume_set(state: &Arc<ServerState>, percent: u8) -> Result<VolumeOutcome, PlaybackOpsError>` that delegates to the new resolve client. Mirror the existing `volume(...)` error mapping.
- [x] 2.3 Unit-test `playback_ops::volume_set`: wiremock POST `/volume/host` with `{ "absolute_percent": 70 }` → happy path; resolver 5xx → `ResolverVolumeFailed`.

## 3. Voice types + tool extraction (mac-studio)

- [x] 3.1 In `crates/radiobox-voice/src/types.rs`, add `PlaybackAction::VolumeSet(u8)`. Fix every exhaustive match across the workspace (compiler-driven).
- [x] 3.2 In `crates/radiobox-voice/src/eval.rs`, map `PlaybackAction::VolumeSet(_) => "volume_set"` for envelope naming.
- [x] 3.3 ~~In `crates/radiobox-voice/src/tools.rs`~~ In `crates/radiobox-orchestrator/src/skills/playback_control/mod.rs` (the regex matcher's real home — tasks.md path was wrong), add a regex matcher that claims `(set (the )?)?volume( to)? (?P<lvl>10|[0-9]|zero|one|two|three|four|five|six|seven|eight|nine|ten)` after wake-strip, with a small word→digit map; emit `PlaybackAction::VolumeSet(level)`.
- [x] 3.4 Unit-test the matcher across the four phrasings × digit/word forms × edge levels (0, 10) — 8+ cases. Include negative cases (`"volume" alone`, `"volume eleven"`, `"set volume"`) that must NOT claim.

## 4. Orchestrator dispatch: VolumeSet branch (mac-studio)

- [x] 4.1 In `crates/radiobox-orchestrator/src/skills/playback_control/volume.rs`, add a `dispatch_volume_set(ctx, resolved, via, level)` sibling to `dispatch_volume`. Validate `level <= 10`; on out-of-range, return the graceful refusal envelope with `result.status == "level_out_of_range"` and a `confirmation` field carrying the spoken phrase "volume goes from zero to ten" so the satellite speaks it.
- [x] 4.2 In the in-range path, compute `percent = level * 10`, call `playback_ops::volume_set`, and build the success envelope per spec (`action: "volume_set"`, `provider`, `level`, `volume_percent`, `clamped`, `confirmation: null`).
- [x] 4.3 Wire `VolumeSet` into the parent `dispatch_playback` (or wherever `PlaybackAction` match lands).
- [x] 4.4 Dispatch tests mirroring the existing `volume_up` tests: BBC happy, Spotify happy (with `.expect(0)` on Spotify API endpoints), clamped, resolver 5xx, out-of-range refusal.
- [x] 4.5 (added during apply) Add `PlaybackControlRequestAction::VolumeSet` + `level: Option<u8>` to `radiobox-common/src/tool_schemas.rs` so the MCP path can carry the level.
- [x] 4.6 (added during apply) In `radiobox-orchestrator/src/http/playback.rs`, extend `execute_playback_control_with_delta` signature with `level: Option<u8>` and add `dispatch_volume_set_mcp` (mirrors `dispatch_volume_mcp`). Handles `missing_level`, `level_out_of_range`, and the happy path.
- [x] 4.7 (added during apply) Thread `args.level` through in `radiobox-orchestrator/src/http/tools.rs`.
- [x] 4.8 (added during apply) MCP dispatch tests in `http/playback.rs`: BBC happy, out-of-range, missing-level.

## 5. Integration + verification (satellite + mac-studio + vm)

- [x] 5.1 Add an end-to-end test (or extend an existing one) that exercises a voice utterance "set volume 7" through the full orchestrator path, asserting the resolver receives `{ "absolute_percent": 70 }`.
- [x] 5.2 Run `make test-local`.
- [x] 5.3 Deploy to UTM (`make deploy-utm`) and verify by speaking the four phrasings (digit + word, levels 0/5/10) into the satellite. Confirm: master mixer lands at expected percent, no TTS speaks on success, idle state silent, out-of-range refusal speaks. **— user-owned manual step; not run during apply.** (Verified by user.)

Note: kitchen-rig perceptual-feel observation is deferred to `.scratch/volume-set-perceptual-feel/` — not blocking this change.
