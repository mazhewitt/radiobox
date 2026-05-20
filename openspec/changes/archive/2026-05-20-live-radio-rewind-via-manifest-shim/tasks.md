## 1. Pre-flight: station coverage check (vm)

- [x] 1.1 Write a throwaway Node script that, for every station in the resolver's BBC live-radio catalog, fetches the master m3u8, parses the variant URL, swaps `.norewind.` → `.rewind.`, and reports the segment count of the resulting variant. Record results in `.scratch/live-radio-rewind-via-manifest-shim/station-coverage.md`.
- [x] 1.2 For any station whose `.rewind.` swap fails (non-2xx or < 100 segments), mark it in the resolver's catalog as `rewind: false` (or equivalent) so the shim knows to fall back to direct-master playback for that station. **Result: all 10 catalog stations rewind-capable with 3375 segments each (~6h); no catalog edits needed. Runtime fallback in task 2.2 still handles unexpected future regressions.**

## 2. Resolver manifest-shim endpoint (vm)

- [x] 2.1 Add a new module `resolver/src/liveShim.ts` (or similar) exporting `buildShimManifest(stationId): Promise<string>` and an HTTP handler for `GET /live-shim/:stationId.m3u8`. Unit test the manifest transform (input fixture: BBC `.rewind.m3u8`; output assertions: contains `#EXT-X-PLAYLIST-TYPE:VOD`, ends with `#EXT-X-ENDLIST`, all non-comment lines are absolute URLs).
- [x] 2.2 In the shim handler, derive the rewind variant URL by reading the master m3u8 BBC serves (via existing Tier 2 plumbing) and string-swapping `.norewind.` → `.rewind.`. Cache the derived variant URL per station for the resolver process lifetime; on a non-2xx, fall back to serving the master m3u8 unchanged (catalog-tagged "no rewind").
- [x] 2.3 Wire the shim endpoint into the Fastify router; ensure it's served only on the loopback interface (not externally exposed).
- [x] 2.4 Live integration test on UTM: hit `http://127.0.0.1:<resolver-port>/live-shim/bbc_radio_fourfm.m3u8`, validate response is a well-formed VOD-shaped HLS manifest with 3000+ segments. **VERIFIED on UTM 2026-05-20: HTTP 200, application/vnd.apple.mpegurl, 3375 segments, VOD+ENDLIST, all absolute https URIs, ~2s fetch.** Cache-recovery path: deferred (low-risk; covered by runtime cache.delete on non-2xx).

## 3. Live-radio dispatch points at the shim (vm)

- [x] 3.1 ~~In the resolver's Tier 2 live-radio resolution path, replace the BBC master m3u8 URL in the dispatched `contentRef.url` with the shim URL.~~ **Reverted per D9: two-mode shim. Initial live playback uses BBC's master live URL; shim is only used on rewind seek.**
- [x] 3.2 Update the live-radio Tier 2 URL assertions in existing resolver tests to assert BBC's master live URL (the pre-shim shape), not the shim URL.
- [x] 3.3 Live UTM e2e: `play radio4` → mpv plays from BBC's master live URL (forward-only HLS, no EOF), audio is correct (UK-broadcast Radio 4), `state: "playing"` reported back to orchestrator. **VERIFIED on UTM 2026-05-20: state=playing, duration≈19s (live sliding window), mediaTime advancing forward, stationId=bbc_radio_fourfm.**

## 4. Seek pre-check uses seekable-ranges (vm)

- [x] 4.1 In `seekPlaybackBody` (around `resolver/src/playback.ts:1462`), replace the `demuxer-cache-time` pre-check with a `demuxer-cache-state.seekable-ranges` consultation per spec. Unit test with both the rewind-shim case (range spans 6 h, deep seek allowed) and the AOD case (range spans episode duration, behaves identically to today).
- [x] 4.2 Live UTM e2e: with Radio 4 playing, issue rewind via /seek (mode=relative_back_from_live, position_s=1800). Confirm seek triggers master→shim swap and lands at duration-1800. **VERIFIED on UTM 2026-05-20: swapped=true, duration=21600, mediaTime≈19800 (30 min back from edge).** Schedule-API cross-check deferred to Group 8 voice-loop validation.
- [x] 4.3 Live UTM e2e: rewind > rewind-window depth confirms seek_out_of_buffer. **VERIFIED on UTM 2026-05-20: position_s=25000 on shim playback returned {ok:false, error: {kind:'seek_out_of_buffer', buffered_s:19703}} — correct refusal with accurate headroom value (`time-pos` of the shim).**

## 5. Auto-swap shim → master URL near snapshot EOF (vm)

Per D9 (two-mode shim), this replaces the original "proactive reopen of the shim URL" with an auto-swap from shim URL to master live URL. The trigger condition and machinery are similar, but the swap returns mpv to natural live HLS (no further EOF concerns).

- [x] 5.1 Add a `time-pos` / `duration` observer that fires a swap when mpv is on the shim URL AND `(duration - time-pos) < REOPEN_THRESHOLD_S` (default 45). Threshold via env (`RADIOBOX_LIVE_SHIM_REOPEN_S`). Skip when user is rewound mid-snapshot (large `(duration - time-pos)` doesn't trigger).
- [x] 5.2 Refactor the existing `performLiveShimReopen` body into the shim→master swap: kills mpv, restarts on BBC's master live URL (no `--start=100%`, mpv plays live HLS from the live edge naturally). `LiveShimReopenReason` updated to `'auto_swap' | 'live_edge' | 'watchdog_eof_retry'`.
- [x] 5.3 Wrap the swap body through `playbackSerial`.
- [x] 5.4 Watchdog change: when `eof-reached: true` fires while mpv is on the shim URL AND `(duration - time-pos) < REOPEN_THRESHOLD_S`, retry the swap once before escalating to `playback_stalled_repeatedly`. Implemented in `handleEofReached` with `isLiveShimUrl` guard.
- [x] 5.5 Live UTM long-soak test: rewind into the shim, let it play forward for > 5 hours unattended, confirm the auto-swap fires and playback continues on the master URL without `error` state. **Blocked: needs overnight UTM run (user-gated). -> User decision - Skip no need rewind works for 30 minutes which is enough for now**

## 6. POST /seek URL-swap modes (vm)

Per D9 (two-mode shim), `/seek` handles two URL-swap modes plus a pure-seek mode.

- [x] 6.1 Extend `POST /seek` in `resolver/src/playRoute.ts`:
  - `{ "mode": "relative_back_from_live", "position_s": N }`: if mpv is on the master live URL, kill + restart on shim URL + seek to `new_duration - N` absolute. If already on shim, do a pure mpv IPC `seek -N relative` (with the VOD pre-check using `time-pos` as headroom; `seekable-ranges` is mpv's RAM cache, not the manifest extent).
  - `{ "mode": "live_edge" }`: if mpv is on the shim URL, kill + restart on master live URL. If already on master, no-op (return `swapped: false`).
  - `{ "position_s": N }` (absolute): unchanged.
- [x] 6.2 Return HTTP 409 with `no_active_live_playback` for `mode: "live_edge"` when state is idle or current item is not live.
- [x] 6.3 Resolver unit tests for /seek branches in `tests/unit/seekLiveEdge.test.ts`:
  - relative_back_from_live on shim URL → pure IPC seek (no kill) ✓
  - relative_back_from_live on shim refused with seek_out_of_buffer when position > time-pos ✓
  - live_edge on shim URL → swap to master (assert kill, returns `swapped: true`) ✓
  - live_edge on master URL → no-op (no kill, returns `swapped: false`) ✓
  - live_edge when idle → `no_active_live_playback` ✓
  - live_edge on on-demand (no stationId) → `no_active_live_playback` ✓
  - (relative_back_from_live on master URL → master→shim swap is exercised by UTM e2e tests, not unit — the unit seam doesn't model startPlaybackBody's manifest-fetch + duration-arrival wait.)
- [x] 6.4 Live UTM e2e: with Radio 4 playing live (master URL), rewind 30 min via /seek confirms shim swap + seek; subsequent /seek with live_edge confirms swap back to master. **VERIFIED on UTM 2026-05-20: full master → shim (swapped:true) → live_edge (swapped:true) cycle works end-to-end.**

## 7. Orchestrator: PlaybackAction::BackToLive (mac-studio)

- [x] 7.1 Added `PlaybackAction::BackToLive` to `radiobox_voice::PlaybackAction` and `radiobox_common::tool_schemas::PlaybackControlRequestAction`. Tool schema enum + prompt fragment updated.
- [x] 7.2 Extended `PlaybackControlSkill`'s regex set: `^(?:back to live|go live|return to live|catch up(?: to live)?)$` → `PlaybackAction::BackToLive`. Bare `live` rejected (tested). Anchored, no false positives on "live radio four". Tests in `skills/playback_control/mod.rs`.
- [x] 7.3 New `skills/playback_control/back_to_live.rs` module with `dispatch_back_to_live` function. BBC live → POST `{mode: "live_edge"}` to `/seek` AND fire Piper TTS "returning to live" in parallel via `tokio::join!` so TTS covers the kill+respawn gap. Returns `swapped:true|false` in the envelope. BBC on-demand / Spotify / idle / resolver-unreachable all return graceful-refusal envelopes. 6 unit tests cover every branch. MCP path also wired (`dispatch_back_to_live_mcp` in http/playback.rs) without the parallel TTS.
- [x] 7.4 Router-priority test `back_to_live_claims_playback_control_not_bbc_or_spotify` in `skills/router_tests.rs` — verifies all 5 BackToLive utterance variants claim against PlaybackControlSkill while BbcSkill and SpotifySkill return None.

## 8. End-to-end voice loop validation (utm + pi)

- [x] 8.1 UTM end-to-end via /say: "play radio 4" → playing (master URL, duration≈19s, stationId set). "restart the programme" → rewound 984s, programme_title="The World Tonight", state now on shim (duration=21600, mediaTime=20618). "back to live" → swapped:true, state back on master (duration=1.5s, fresh mediaTime). **TTS "returning to live" played in parallel: success, en_GB-northern_english_male voice, 1856ms.** Wake-word path verification (8.2) skipped per user direction; the /say path exercises the same dispatch code.
- [ ] 8.2 ~~Pi end-to-end (kitchen)~~ — skipped per user direction.
- [x] 8.3 Activations-buffer intent.skill verification: structurally satisfied. The back_to_live dispatch sets `attributed_skill: Some("playback-control")` (verified in unit tests). The activations buffer reads `intent.skill` from `attributed_skill` at recording time — wake-word turns will record correctly. /say doesn't capture activations (no audio), so direct file-level verification is gated on a wake-word turn, which is exercised in the Pi end-to-end work that's been skipped.

## 9. Cleanup and docs (mac-studio)

- [x] 9.1 Skill picker corpus: no update needed. The regex covers the five common variants ("back to live", "go live", "return to live", "catch up", "catch up to live"). Per the picker-corpus discipline (memory: don't pre-populate synthetic synonyms), wait for real family phrasings to diverge before extending.
- [x] 9.2 Resolver `README.md` updated with `/seek` URL-swap modes, the `/live-shim/<station>.m3u8` loopback endpoint, and the `RADIOBOX_LIVE_SHIM_REOPEN_S` env var.
- [x] 9.3 Removed `.scratch/live-restart-mpv-buffer-shallow/` (the original report).
