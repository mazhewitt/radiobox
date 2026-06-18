# Wake-loop has 4 dispatch paths; unify after AEC lands

Status: DONE (2026-06-18) — collapsed to 2 paths now that XVF3800 AEC has
landed (wire-xvf3800-mic / aec-residual-monitoring / 48khz-profile /
pipewire-single-owner-xvf all archived). The preroll-rescue path (path 2)
and the `was_playing` gate were removed; `turn_policy.WavSource.PREROLL_ONLY`
and the dead `count_speech_chunks_offline` / `DEFAULT_PREROLL_DISPATCH_SPEECH_MS`
are gone. Remaining paths: live-speech (path 1) and boop-then-listen
(path 3 + 4 give-up). The deliberate 500 ms snappy first-window bail was
KEPT (not widened to 1500-2000 ms per the early proposal below) — the
boop-then-listen second window is the catch for a slight post-wake pause,
and OpenWakeWord threshold tuning is the proper fix for the rare
wake-fired-late one-shot, not a longer silent first window. This unblocks
the no-wake follow-up capture path (continued-conversation Change 2, Group 4).

## What's there now

The satellite wake loop (`satellite/src/wakeword.py:run_loop`) has 4
distinct dispatch paths after `unified-barge-in` (2026-05-12) shipped:

1. **Live-VAD speech path**: first VAD window endpoints with
   `speech_seen=true`. Dispatch is `preroll + live_capture`, with a
   speech-end tick + deferred speech ack scheduled at
   `+RADIOBOX_ACK_GRACE_MS` (default 1500 ms) — the ack is cancelled
   by `/play-canned/<id>` if a result-bearing dispatch arrives first.
   Used for one-shot during silence: "hey jarvis play radio 4".
   *(Updated 2026-05-23 by `defer-speech-ack-with-tick`; previously
   fired the eager `play_canned_ack()` which overlapped fast results.)*

2. **Post-wake preroll rescue**: first window bails on no-speech, but
   offline VAD on the post-wake-detect portion of the preroll shows
   ≥96 ms of voiced speech. Dispatch is `preroll only`. No tick (no
   user-anchored speech-end moment), but the deferred ack IS scheduled
   at `+RADIOBOX_ACK_GRACE_MS` so slow result paths still get the
   "still working" cue (cancelled by `/play-canned/<id>` on fast paths).
   Catches the case where the wake detector fires LATE relative to a
   short command — "hey jarvis stop" said in <600 ms, where "stop"
   ends before capture-open. Suppressed when `/listening/start` reports
   playback was active (preroll would be radio audio).

3. **Boop-then-listen second window**: first window bails AND
   preroll-rescue doesn't apply. Late-boop fires as a "go ahead"
   prompt, capture re-opens with 3 s patience. If second window
   captures speech → dispatch second window only, NO tick AND NO
   deferred ack on this branch (the boop already served as "I'm
   listening" feedback; the orchestrator's post-action confirmation
   follows within a few hundred ms for fast-path commands).

4. **No-speech-after-boop**: second window also bails. Return to
   wake-listening with no dispatch. True cancel.

Plus an orchestrator-side branch: when the dispatched WAV's transcript
strips to empty (e.g. just the wake phrase reached ASR), the
orchestrator's `stripped_empty` short-circuit POSTs
`/play-canned/boop` and skips the LLM. This produces a satellite-local
boop without going through a second VAD window — partially overlapping
with path 3's semantics.

## Why it's like this

Each path was added in response to a real UX problem on UTM:

- Path 1 was always the goal (one-shot).
- Path 2 plugged the "stop is so short the wake fires after it"
  failure mode (turn-by-turn evidence on UTM 2026-05-12).
- Path 3 was the "Option 2" reframe: the original spec made the boop
  informational-only, but real usage needed it back as a "go ahead, I'm
  still listening" prompt. The second window was the natural way to
  honour that.
- Path 4 is the genuine give-up condition.

Each path has a specific gating condition; together they cover all
observed user patterns. But the cognitive load to remember which
branch fires when is high, and the test surface mushroomed.

## Why now isn't the right time to refactor

Two of the branches exist specifically to compensate for missing
hardware AEC. Once the XVF3800 ships and the AEC reference stream is
wired (see `.scratch/preroll-radio-bleed-needs-aec/`):

- The preroll won't be polluted with playback audio anymore, so the
  `was_playing` gate on path 2 can be removed (or relaxed).
- The boop won't bleed into the second window's leading edge, so the
  ~250 ms sleep after firing it can be removed.
- The min-speech filtering can be tightened, possibly collapsing
  path 2 and path 3 into one "listen with rescue".

Refactoring now would either bake AEC-absent assumptions into the
new structure, or guess at AEC-present behaviour without evidence.
Better to wait until Slice 9 lands, measure the new failure modes,
and then unify.

## Proposed shape post-AEC

A single dispatch path with two endpoint conditions:

```
on wake:
    open capture (preroll + live)
    run VAD with a generous no_speech window (e.g. 1500-2000ms)
    if speech captured before timeout:
        dispatch (preroll + live)
    else:
        play boop
        re-open capture for follow-up
        dispatch follow-up OR return
```

Two paths: live-speech vs boop-then-listen. The post-wake-preroll
rescue (path 2) goes away because the preroll boundary issue
(wake-fire-late) is mitigated by either the longer no_speech window
or by tuning OpenWakeWord's threshold once we trust the mic.

## Tests to preserve in the refactor

- `test_alsa_mode_does_not_play_boop_before_capture`
- `test_dispatched_wav_includes_preroll_before_wake_detect`
- `test_alsa_no_speech_bail_plays_exactly_one_late_boop`
- `test_alsa_boop_then_speech_dispatches_second_window`
- The `chime::tests::restore_after_listen_*` orchestrator unit tests

These cover the user-observable UX contracts; the implementation
under them can change.

## Related

- `openspec/changes/unified-barge-in/` (this change)
- `openspec/changes/archive/2026-05-23-defer-speech-ack-with-tick/`
  (shipped 2026-05-23; resolved the ack-overlap-on-fast-paths failure
  mode that the now-deleted `canned-ack-overlaps-confirmation` scratch
  raised — Option D + Option E both landed)
- `.scratch/preroll-radio-bleed-needs-aec/` (the AEC dependency)
