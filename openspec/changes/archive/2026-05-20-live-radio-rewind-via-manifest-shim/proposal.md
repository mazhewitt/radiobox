## Why

Today, "restart the programme" on a BBC live station returns `rewind_out_of_buffer` every time, even though BBC's web player can rewind freely through several hours of history on the same underlying HLS feed. A 2026-05-20 spike traced the root cause: BBC's master `.m3u8` resolves to a `.norewind.m3u8` variant (only 5 segments / ~30 s of audio). The sibling `.rewind.m3u8` variant carries ~6 hours of segments but, because it lacks `EXT-X-PLAYLIST-TYPE:VOD` / `EXT-X-ENDLIST` tags, ffmpeg's HLS demuxer treats it as forward-only live and refuses to fetch historical segments regardless of mpv flags or version. The same spike proved that a resolver-side manifest-rewrite shim (≈30 lines) unlocks full 6-hour seekability without an mpv upgrade or new runtime dependency. This delivers BBC-website parity for the live-radio capability in Phase 3.

## What Changes

- Resolver gains an internal manifest-shim endpoint (`GET /live-shim/<station_id>.m3u8`) that fetches BBC's `.rewind.m3u8` variant, injects `#EXT-X-PLAYLIST-TYPE:VOD` and `#EXT-X-ENDLIST`, rewrites relative segment URIs to absolute Akamai URLs, and serves the result to mpv.
- Live-radio Tier 2 resolution returns the shim URL (not BBC's master `.m3u8`) so mpv sees a fully-seekable 6-hour VOD-shaped stream.
- Resolver watches `time-pos` approaching `duration` (the snapshot's stale live edge) and seamlessly reopens mpv with a fresh snapshot so long sessions don't fall off the end of a frozen manifest (would be a regression vs current behaviour where the live HLS feed plays indefinitely).
- The existing seek pre-check in `seekPlaybackBody` (currently consults `demuxer-cache-time`, which only reports demuxed RAM and lies about playlist headroom) is replaced with a check against `demuxer-cache-state.seekable-ranges` — now an honest source of truth.
- New utterance + skill: **"back to live"** / **"go live"** / **"live"** triggers a forced resolve-and-reopen, landing the user at the current live edge of a fresh snapshot.
- Watchdog logic distinguishes `eof-reached: true` on the stale snapshot edge (→ reopen with fresh shim) from real playback failure (→ existing error path).
- `.norewind` → `.rewind` variant swap is verified to work on the full BBC live-radio station set (not just Radio 4) before rollout.

## Capabilities

### New Capabilities
- *(none — every behaviour change extends an existing capability)*

### Modified Capabilities
- `live-radio`: add the "rewind into broadcast history" requirement (the user-facing parity behaviour), add the "return to live" requirement, and add the "session does not die at snapshot edge" non-regression requirement.
- `playback`: the seek pre-check semantics change (consult playlist range, not RAM cache) and the watchdog distinguishes stale-edge EOF from playback failure. These are generic to any VOD-shaped HLS source the resolver might play, not just live radio.
- `skill-routing`: add the `back-to-live` route mapping utterance phrasings to the new skill dispatch.

## Impact

- **Code**: `resolver/src/playback.ts` (seek pre-check, watchdog EOF handling, auto-reopen logic), new resolver module for the manifest shim, `crates/radiobox-orchestrator` skill dispatch for "back to live".
- **Specs**: `openspec/specs/live-radio/spec.md`, `openspec/specs/playback/spec.md`, `openspec/specs/skill-routing/spec.md`.
- **Runtime / deployment**: none — no mpv version change, no new package, no Containerfile edit. Resolver container's existing Node HTTP service grows one route.
- **External dependencies**: continues to rely on BBC serving the `.rewind` variant alongside `.norewind` at the same Akamai pool URL. The shim is the only piece of code that knows about this URL pattern.
- **Test surface**: UTM end-to-end "play radio4 + restart the programme" goes from `rewind_out_of_buffer` to actually rewinding; new "back to live" e2e; long-session soak (>1 h of unattended playback) to validate auto-reopen.
