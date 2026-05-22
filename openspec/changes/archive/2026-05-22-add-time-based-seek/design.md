## Context

Today the orchestrator's `playback_control` action enum exposes coarse seeks only: `Restart` (jump to programme/episode start, schedule-aware on live) and `BackToLive` (jump to live edge). The resolver's `POST /seek` already has the primitives needed for fine-grained seek — absolute on-demand, `relative_back_from_live` (kill+restart on shim URL), and `live_edge` (shim→master swap) — but there's no orchestrator surface or `/seek` mode that combines them into "rewind/forward N seconds/minutes/hours."

Affected surfaces:
- `crates/radiobox-orchestrator`: skill regex, dispatch, provider-aware ops, MCP tool schema.
- `crates/radiobox-voice`: `PlaybackAction` enum.
- `crates/radiobox-common`: tool schemas.
- `resolver/`: `POST /seek` accepts new modes.
- Picker corpus: real family phrasings (no synthetic synonyms — see [[feedback_picker_corpus_actual_family_phrasings]]).

Parsing reuse: `crates/radiobox-orchestrator/src/skills/timer.rs::parse_duration` already handles "10 minutes", "an hour", "half an hour", "twenty-five minutes", "an hour and a half", number words 0–99, and unit aliases. We promote it (or its core) to a shared module rather than reimplement.

## Goals / Non-Goals

**Goals:**
- "Hey Jarvis, rewind 5 minutes / skip forward 30 seconds / go back an hour" works on BBC on-demand, BBC live (both at-edge and shim/rewound), and Spotify in v1.
- Single round trip on the BBC paths via a new `/seek` mode (resolver does arithmetic + clamping).
- Spoken confirmation on the success paths to mask latency.
- Bare verbs ("rewind", "forward") refuse cleanly and ask for an amount.
- Reuse the existing `playback_ops::*` dispatch shape — no new ownership boundary.

**Non-Goals:**
- No bookmarking / "rewind to last thing I missed."
- No automatic "skip N% of the episode" — only absolute durations.
- No chapter-based skip (BBC mediaselector exposes none).
- No "rewind to N o'clock" / wall-clock seek; that's a separate feature against the schedule.
- No new dependencies. Reuses existing duration parser, existing mpv IPC, existing Spotify Web API client.

## Decisions

### D1. Action shape: extend `PlaybackAction` with a structured variant

`PlaybackAction::SeekRelative { delta_s: i32 }` (negative = rewind, positive = forward). Joins `Restart`/`BackToLive`/`VolumeUp` as a structured variant in the same enum.

**Alternative considered:** new MCP tool `seek_relative`. Rejected — restart, back_to_live, pause, and volume all live inside `playback_control` already; introducing a second tool would split a coherent surface and require its own skill registration, picker corpus, prompt fragment. Keeping it inside `playback_control` is the [[feedback_no_overengineering]] move.

### D2. Parsing: regex fast path + LLM fallback, sharing `parse_duration`

Two paths into the same `SeekRelative` dispatch:
1. **Regex fast path** in `PlaybackControlSkill`. Patterns match `^(rewind|go back|skip back) <dur>$` and `^(forward|fast forward|skip ahead|skip forward) <dur>$` where `<dur>` is captured and run through the promoted `parse_duration`. Sign assigned by the verb family.
2. **LLM aggregator path** (existing): the `playback_control` tool's schema gains a `seek_relative` action with `delta_s: integer (signed seconds)`. The aggregator emits it for utterances the regex misses (looser phrasings, unusual unit combinations).

**Alternative considered:** regex-only. Rejected — natural phrasings ("take it back a couple of minutes", "play that bit again") aren't worth growing the regex for. Keep the regex tight, let the LLM handle the long tail. Honours [[feedback_picker_as_overlay_not_replacement]] — the regex is the cheap fast path, the LLM is the overlay.

**Alternative considered:** LLM-only. Rejected — the common phrasings ("rewind 5 minutes", "skip forward 30 seconds") have a tight grammar and the round-trip latency is real on cold cache.

**`parse_duration` reuse:** promoted from `skills/timer.rs` to `skills/shared/duration.rs` (or `radiobox-voice::duration`). Same function, two callers. Output is `u64` seconds; the seek caller wraps with the sign from the verb.

### D3. Resolver `/seek`: new mode `relative_on_demand`

For BBC on-demand, the resolver computes `new_pos = clamp(pos + delta_s, 0, duration_s - 2)` and issues `seek <new_pos> absolute` via mpv IPC. The clamp at `duration_s - 2` avoids mpv auto-advancing on a "forward" command (the user asked to skip, not to end the track); the natural file end follows on its own.

Request shape:
```
POST /seek { "delta_s": -300, "mode": "relative_on_demand" }
→ { "ok": true, "result": { "position_s": <new_pos>, "clamped": "begin"|"end"|null } }
```

`clamped` is the signal the orchestrator uses to switch the spoken confirmation to the edge phrasing ("at the end of <title>").

**Alternative considered:** orchestrator reads `/state`, computes, sends absolute. Rejected — two HTTP round trips on the local network for every fine seek; the latency tax compounds when the user issues several in a row. The resolver already owns mpv state; arithmetic belongs alongside that.

### D4. BBC live: forward-while-rewound and live-edge auto-swap

Forward delta on live splits by mpv URL state (mirrors the existing rewind branching):

- **Live edge (mpv on master URL):** forward is meaningless. Return `{ ok: true, result: { action: "seek_relative", status: "at_live_edge" } }`. Orchestrator speaks "already at the end."
- **Rewound (mpv on shim URL):** issue mpv IPC `seek +delta_s relative`. Pre-check against `demuxer-cache-state.seekable-ranges` (matching the existing rewind precheck). If the target ≥ live-edge offset, the resolver runs the existing kill+restart-on-master sequence (the `live_edge` machinery) and the response carries `status: "swapped_to_live"`. Orchestrator speaks "back at live."

Request shape:
```
POST /seek { "delta_s": +300, "mode": "relative_within_buffer" }
→ { "ok": true, "result": { "status": "seeked"|"swapped_to_live", "position_s": <…> } }
```

Negative delta in `relative_within_buffer` falls through to the same `relative_back_from_live` semantics that exist today, so the orchestrator can use one mode for both directions on the shim path.

**Alternative considered:** overload `relative_back_from_live` with negative `position_s`. Rejected — the existing mode is positive-only and named by direction; flipping its sign convention is the kind of compatibility break that bites later.

### D5. Spotify: read-then-seek with clamping

Spotify Web API seek is absolute. Order:
1. `GET /v1/me/player` → current `progress_ms`, `item.duration_ms`.
2. `new_ms = clamp(progress_ms + delta_s*1000, 0, duration_ms - 2000)`.
3. `PUT /v1/me/player/seek?position_ms=<new_ms>&device_id=<librespot>`.
4. If `progress_ms + delta_s*1000 >= duration_ms`, emit `clamped: "end"` and the orchestrator speaks "at the end of <title>."

Two round trips on Spotify is acceptable — the path is rare relative to BBC and Spotify's API doesn't expose a relative seek.

**Risk:** `GET /v1/me/player` returns null/204 if Spotify thinks playback is stale even when our `current_provider == Spotify`. The orchestrator falls back to the existing "Spotify Connect device disappeared" graceful refusal envelope.

### D6. Provider routing in `playback_ops::seek_relative`

Single owner for provider dispatch, mirroring `playback_ops::restart` and `playback_ops::back_to_live`:

```
playback_ops::seek_relative(ctx, delta_s) ->
    match current_provider {
        Bbc => match resolver_state.kind {
            OnDemand => POST /seek { delta_s, mode: "relative_on_demand" }
            Live { url: Master } if delta_s < 0 => POST /seek { position_s: -delta_s, mode: "relative_back_from_live" }
            Live { url: Master } if delta_s >= 0 => already-at-edge refusal
            Live { url: Shim } => POST /seek { delta_s, mode: "relative_within_buffer" }
        }
        Spotify => spotify::seek_relative(delta_s)
        Idle => nothing-playing refusal
    }
```

The orchestrator does not branch on URL shape itself — it asks `/state` for `kind` and a new optional `live_mode: "edge"|"shim"` field, or uses the resolver's own `relative_within_buffer` mode which already encodes the branching internally. We pick the latter to keep `/state` unchanged: the orchestrator always picks the mode by `kind`, the resolver branches internally on its mpv URL.

### D7. Spoken confirmations

Default success: "rewound 5 minutes" / "forward 5 minutes" (number rendered from `|delta_s|`, unit picked by largest natural granularity — 60s → "1 minute", 90s → "90 seconds", 3600s → "1 hour", 5400s → "1 hour 30 minutes"). Speech runs in parallel with the playback call via the existing `tokio::join!` pattern in `dispatch_playback` so it covers latency.

Edge phrasings:
- `clamped: "end"` (on-demand or Spotify ran past duration): "at the end of <title>"
- `status: "at_live_edge"` (live forward at edge): "already at the end"
- `status: "swapped_to_live"` (live forward crossed edge): "back at live"
- `status: "rewind_out_of_buffer"` (live rewind past buffer): existing "can't rewind that far on live radio"
- nothing playing: "nothing's playing to seek" (graceful refusal)
- bare verb, no amount: "rewind how much?" / "forward how much?"

Confirmation rendering reuses the existing canned-confirm + Piper TTS dispatch in `dispatch_confirmation`. The known durations 30s/1m/5m/etc. that hit most often can be baked as canned WAVs if the latency budget calls for it, but ship with Piper first.

### D8. Bare-verb policy

Regex deliberately does *not* match bare "rewind" / "forward" — there's no canonical default we want to commit to (15s? 30s? podcast-app-style 15s?), and the user is unlikely to mean exactly the default. The LLM aggregator path, if it does fire on a bare verb, surfaces it as `seek_relative { delta_s: 0 }` or omits `delta_s`; either way the orchestrator returns the "rewind how much?" refusal.

## Risks / Trade-offs

[Risk] Live forward across the shim→master swap introduces a perceptible audio glitch — the same kill+restart cost the existing rewind path pays.
→ Mitigation: same as today. Spoken "back at live" covers the gap; we accept the existing trade-off.

[Risk] Spotify two-round-trip path is slow on cold network — the `GET /v1/me/player` call can take 200–600ms before the seek is even issued.
→ Mitigation: parallel TTS dispatch ("rewound 5 minutes") fires before the GET resolves, so user hears acknowledgement immediately. Same pattern as the restart path.

[Risk] `parse_duration` was written for timers and clamps to `u64`. Sign comes from the verb, so we always know it — but the function returns `Option<u64>` and the caller must reject 0 and absurd values (>24h).
→ Mitigation: caller-side validation: reject 0, cap at 12 hours.

[Risk] Picker corpus has no real family phrasings yet — synthetic rows are forbidden per [[feedback_picker_corpus_actual_family_phrasings]].
→ Mitigation: ship the regex path first (covers ≥90% of likely phrasings), then add picker rows from observed activations once the feature is live.

[Risk] Live-edge "already at the end" phrasing could surprise users — "the end" reads like an on-demand concept.
→ Mitigation: alternate phrasings ("you're already at live", "can't skip past live") are easy to A/B once the path is exercised. Ship with "already at the end" and observe.

[Risk] Resolver's existing `relative_back_from_live` precheck uses `demuxer-cache-state.seekable-ranges` (not `demuxer-cache-time`) — we must apply the same precheck in `relative_within_buffer` or forward seeks will silently stall mpv at the live edge.
→ Mitigation: explicit task in `tasks.md` to mirror the precheck.
