# The after-boop second window's 3 s patience is too tight — 43% of them time out

Status: ready-for-agent (triaged 2026-08-01 — decision recorded below)
Priority: medium — raised in practice by 01's fix (2026-07-29): the
`stripped_empty` short-circuit now re-prompts into THIS window, so its patience
governs both variants of "Hey Jarvis" + pause, not just the no-tick one
Reported: 2026-07-29
Reporter: mazda (prod — same report as 01; this is the no-tick variant)

## Symptom

User says "Hey Jarvis", pauses, hears the boop, speaks their command — and the
box gives up before (or just as) they start. Audibly distinguishable from
[01](01-stripped-empty-boop-arms-no-window.md): **no tick**, and ~2.8 s after
the boop the box says "I didn't catch that".

## Evidence (Loki, Pi, 2026-07-29 UTC — turn `d325c4db-f41a-41c6-af98-71f7e9209814`)

```
05:07:59,618 wake detected model=hey_jarvis confidence=0.963 capturing 4000 ms
05:07:59,833 wake.capture_open t_since_detect_ms=214 preroll_bytes=20480
05:08:00,168 wake.no_speech model=hey_jarvis confidence=0.963 no_speech_ms=500   ♦ BOOP
05:08:03,207 wake.no_speech_after_boop model=hey_jarvis — returning to listening
05:08:03,588 capture flush: dropped 64 buffered frame(s) post-turn (ghost-wake guard)
```

Spans:

- `wake.capture` — `dur_ms=311, preroll_boundary_speech=false, vad_speech_ms=0,`
  `vad_no_speech_bailed=true` (a clean window-1 bail — the branch 01 misses)
- `wake.capture_after_boop` — `dur_ms=2789, no_speech_ms=3000, vad_speech_ms=0,`
  `vad_no_speech_bailed=true`

### Population (7 days, `wake.capture_after_boop` spans)

| | count |
|---|---|
| second windows opened | 46 |
| timed out (`vad_no_speech_bailed=true`) | **20** |
| dispatched | 26 |

Every one of the 20 bails has `dur_ms` in a **90 ms band: 2700–2790**. That is
the ceiling, not a distribution — these turns did not fail for varied reasons,
they all ran out of clock. Successful windows by contrast span `dur_ms`
793–3664.

`wake_to_command_gap_ms` on the successes (measured from wake-detect) clusters
at **1200–1440** but tails out to 2263, 2320, 2383, 2884, 2904, 3194, 3371,
3605, 4652 — i.e. a substantial minority of real users take 2–4 s to start,
and they are landing right on the edge.

Three bails have a speech onset stamped that never latched the 200 ms
consecutive-speech gate: `7eebdde8` (gap 967), `4acf1229` (gap 2253),
`aaa04bcb` (gap 3523). `4acf1229` is the clip
`voice-reliability/02-vad-short-command-endpointing` explicitly recorded as
**"honestly NOT fixed"** — it is still failing in prod.

## Root cause

The window is 3000 ms of **audio**, and it starts while the cue is still
sounding (`satellite/src/windows.py:77-89`):

```
t=0.00  play_late_boop()            (async; boop.wav is 0.40 s)
t=0.25  time.sleep(0.25) ends, vad.reset(), window opens
t≈2.79  3000 ms of audio consumed with no speech → bail
```

So the user gets ~**2.4 s after the boop finishes** to *start* speaking, and
200 ms of continuous speech (`DEFAULT_VAD_MIN_SPEECH_MS`) must land inside
that. For a cue whose entire purpose is "you may now think and speak", that is
tight — the box is less patient than the human it just prompted.

`DEFAULT_SECOND_WINDOW_NO_SPEECH_MS = 3000` (`satellite/src/config.py:35`) was
inherited from when the boop meant "gave up", before it was repurposed as the
"go ahead" prompt.

## Spec/code drift found while diagnosing (fix regardless of the above)

`openspec/specs/wake-word-loop/spec.md:407,415,439` all name
**`RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS`** as the knob for this window.
There is no such env var: `satellite/src/config.py:35` is a bare module
constant, it is not parsed in `from_env`, and `windows.py:88` /
`windows.py:204` read `config.DEFAULT_…` directly. The value cannot be tuned
per host — it needs a code change and an image rebuild. Worth wiring up the
env var either way, since it makes the tuning below a `group_vars` edit rather
than a redeploy.

## Fix directions (pick during triage)

1. **Raise the patience** to 5000–6000 ms. Against the 7-day data this
   recovers most of the 20 bails outright (all the sub-4 s onsets). Cost: a
   silent false wake now holds the duck ~3 s longer before "I didn't catch
   that". Cheap, reversible, and measurable from the same span.
2. **Anchor the clock to the end of the cue, not its start.** The window
   currently opens 0.25 s into a 0.40 s boop, so ~0.15 s of its budget is
   spent on its own prompt. Waiting for the boop to drain before starting the
   no-speech clock is a small, principled win independent of (1). Note the
   existing warm-up gate-wait already anchors the boop itself to the amplifier
   gate (`.scratch/wake-warmup-boop-race`) — the same reasoning applies one
   step further down.
3. **Relax `min_speech_ms` in window 2** the way window 1 is relaxed. Would
   pick up the three onset-stamped bails. Higher risk — window 2 has no
   preroll evidence to justify the relaxation, so this needs a corpus-replay
   pass against the false-wake clips before it can be trusted.
4. Wire `RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` for real (see drift above)
   so 1 is tunable without a rebuild.

## Decision (mazda, 2026-08-01)

**Do 1 + 4: raise the patience to 5000 ms and wire
`RADIOBOX_WAKE_SECOND_WINDOW_NO_SPEECH_MS` for real.** Against the 7-day data
5 s recovers every sub-4 s onset, which is all 20 bails bar the 4652 ms tail.
The env var makes any further tuning a `group_vars` edit rather than a
satellite image rebuild, and closes the spec/code drift recorded above in the
same change.

Deliberately NOT in scope: 2 (anchoring the clock to the end of the cue) and 3
(relaxing `min_speech_ms` in window 2). 3 stays blocked on a corpus-replay pass
against the false-wake clips, as written. 6 s was rejected because the
false-wake rate is still unmeasured, and a longer window means a longer audio
duck on every silent false wake.

Acceptance sketch: after the change, `wake.no_speech_after_boop` as a share of
`wake.capture_after_boop` spans drops materially below the current 20/46, with
no increase in false-wake dispatches (check against the wake-clip corpus
labels).

## Files

- `satellite/src/windows.py:44-160` (`_run_second_window`)
- `satellite/src/config.py:27-35` (`DEFAULT_SECOND_WINDOW_NO_SPEECH_MS`)
- `satellite/src/vad_capture.py:171-282` (`vad_endpointed_capture`, the gate)
- `openspec/specs/wake-word-loop/spec.md:407,415,439` (the phantom env var)
- Sibling: [01-stripped-empty-boop-arms-no-window.md](01-stripped-empty-boop-arms-no-window.md)
- Related: `.scratch/wake-warmup-boop-race/01-cold-boop-swallowed-first-wake-after-idle.md`
  (same window, different failure — a swallowed cue rather than a short one)

## Repro / replay

LogQL for the population:
`{unit="radiobox-wakeword.service"} |= "wake.capture_after_boop"`, then filter
spans on `attrs.vad_no_speech_bailed`. Clips for every turn_id above are in the
NAS wake-clip corpus (`/volume1/docker/radiobox-logs/wake-clips/date=*/`),
though note the clip only covers preroll + window 1 — **window 2's audio is
not spooled**, which is why this issue had to be diagnosed from span timings
alone. Spooling the second window would make this class directly replayable
through `satellite/tools/replay_vad.py`; worth considering as a sub-task.
