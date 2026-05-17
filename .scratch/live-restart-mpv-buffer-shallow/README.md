# Live-radio restart returns `rewind_out_of_buffer` because mpv's demuxer cache is shallow

Status: ready-for-agent
Reported: 2026-05-17
Reporter: mazda (surfaced during UTM e2e for playback-control-skip-volume task 9.3)
Risk: Medium — restart spec is fully wired but the user-facing behavior on BBC live is "I can't rewind that far on live radio" every time

## Symptom

After `make deploy-utm` of [`playback-control-skip-volume`](../../openspec/changes/archive/), running:

```
curl -s -X POST -H "content-type: application/json" -d '{"text":"play radio 4"}'        http://127.0.0.1:8080/say
curl -s -X POST -H "content-type: application/json" -d '{"text":"restart the programme"}' http://127.0.0.1:8080/say
```

→ first call: `state: "playing"`, `station_id: "bbc_radio_fourfm"`, tier2 win. Good.

→ second call:
```json
{ "ok": true,
  "result": {
    "action": "restart",
    "kind": "live",
    "provider": "bbc",
    "status": "rewind_out_of_buffer"
  } }
```

The spoken refusal "can't rewind that far on live radio" fires. The schedule lookup itself succeeded — RMS API returned the currently-airing programme (e.g. "Sunday" 06:10–06:54 UTC), the orchestrator computed `delta_s = now - start_time` (~40 minutes in this test), POSTed `{ position_s: 2400, mode: "relative_back_from_live" }` to resolver `/seek`, and the resolver's pre-check via `demuxer-cache-time` returned ~20-60 seconds — much less than 2400.

## Root cause

mpv's `demuxer-cache-time` reports the bytes already pulled into RAM, not what's reachable in the HLS sliding window. BBC live HLS playlists typically expose ~3-4 hours of segments behind the live edge, but mpv won't fetch them retroactively without one of:

- `--hls-live-restart` (the right knob, asks mpv to start from the beginning of the live playlist instead of the live edge)
- `--demuxer-max-back-bytes=<large>` paired with proactive seek-back (mpv has to be told to fetch and cache)
- A different player invocation strategy: open the playlist with a positional bias

`buildMpvArgs` in [resolver/src/playback.ts](../../resolver/src/playback.ts) currently uses defaults (`--cache=yes`, ffmpeg HLS reconnect) but no `--hls-live-restart` and no large back-cache.

## Proposed approach

Two-step:

1. **Spike**: add `--hls-live-restart=yes` to the live-radio mpv args and re-test restart on a long-running stream. Does `demuxer-cache-time` then reflect the playlist sliding window? If yes, the pre-check passes for typical rewind sizes and the actual `seek -<n> relative` works.

2. **Tune `--demuxer-max-back-bytes`**: BBC HLS audio is ~128kbps → ~57 MB per hour. For a 2-hour back-rewind allowance, set `--demuxer-max-back-bytes=128MiB`. Larger = more RAM held by mpv during playback, even when not rewinding. Tune for the Pi's available memory.

The pre-check + post-check logic in `seekPlaybackBody` already handles the case correctly; only the mpv launch args need tweaking. The orchestrator dispatch and spec behaviour are unchanged.

## Files

- [resolver/src/playback.ts](../../resolver/src/playback.ts) — `buildMpvArgs` (around line 460–510) is where live HLS mpv args are constructed.
- [resolver/tests/unit/seekPlaybackBody.test.ts](../../resolver/tests/unit/seekPlaybackBody.test.ts) — the existing out-of-buffer tests should still pass; the "successful rewind" path becomes reachable on real streams after this fix.

## Out of scope (intentionally)

- Refactoring the whole live-radio launch path. This is a one-or-two-arg mpv tweak.
- Pre-fetching the entire programme history on a play. The HLS demuxer should fetch on-demand when the seek lands in unbuffered territory; we just need to remove the "start at live edge" default.

## Related

- [`playback-control-skip-volume` design D8](../../openspec/changes/archive/) — covers the schedule-aware-rewind logic that is already wired and works once mpv can actually fetch the old segments.
- Memory [`project_pi_audio_three_sinks`](../../../.claude/projects/-Users-mazdahewitt-projects-Radiobox/memory/project_pi_audio_three_sinks.md) for mpv invocation context.
