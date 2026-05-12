## 1. Satellite: pre-capture preroll ring buffer (satellite)

- [x] 1.1 Add `RADIOBOX_WAKE_PREROLL_MS` env knob (default 1500) to satellite config loader
- [x] 1.2 Lower `RADIOBOX_WAKE_VAD_NO_SPEECH_MS` default from 1500 to 1000 (gates the late-boop)
- [x] 1.3 Implement rolling ring buffer in the mic-capture loop at VAD sample rate/format, sized to hold at least `RADIOBOX_WAKE_PREROLL_MS` ms + a small safety margin
- [x] 1.4 Stamp each ring-buffer chunk with a monotonic timestamp so `slice_from(T - PREROLL_MS)` is precise
- [x] 1.5 Expose a `slice_from(timestamp_ns)` accessor that returns PCM bytes from the requested timestamp through "now"
- [x] 1.6 Unit test: cold-start service (buffer not yet full) returns partial slice and logs `wake.preroll_partial`
- [x] 1.7 Unit test: full-buffer slice returns exactly the bytes between two timestamps
- [x] 1.8 Unit test: dispatched WAV begins approximately `RADIOBOX_WAKE_PREROLL_MS` ms before the wake-detect timestamp

## 2. Satellite: remove pre-capture boop, open capture immediately (satellite)

- [x] 2.1 Delete the synchronous `play_boop()` + `sounddevice.wait()` call between `_post_listening_start()` and `open_capture()` in the wake loop
- [x] 2.2 Capture-open SHALL read the preroll slice from `T - RADIOBOX_WAKE_PREROLL_MS` through capture-open-timestamp and prepend it to the WAV builder
- [x] 2.3 Preserve the existing `/listening/start` POST and its 500 ms timeout — only the cue is removed
- [x] 2.4 Update wake-loop diagnostics: log `wake.capture_open` with `t_since_detect_ms` and `preroll_bytes`
- [x] 2.5 Fixture-mode behaviour unchanged (already skipped the pre-capture cue) — add a regression test that asserts no boop is played in fixture mode

## 3. Satellite: late-boop on no-speech bail (satellite)

- [x] 3.1 In the no-speech bail branch (capture terminates without `speech_seen=true`), call the existing canned-ack player on `boop.wav` as a fire-and-forget play
- [x] 3.2 Late-boop SHALL NOT block return-to-listening — re-arm the wake detector before the WAV drains
- [x] 3.3 Suppress late-boop in `fixture` mode (regression test)
- [x] 3.4 Missing `boop.wav` SHALL log WARN and return to listening without crashing (existing graceful-degrade path)
- [x] 3.5 Unit test: no-speech bail triggers exactly one `play(boop.wav)` call on the canned-ack sink
- [x] 3.6 Unit test: speech-captured path triggers zero `play(boop.wav)` calls (the post-capture canned ack handles confirmation)

## 4. Orchestrator: wake-phrase strip on ASR transcript (mac-studio)

- [x] 4.1 Add `RADIOBOX_WAKE_PHRASE_STRIP_REGEX` config (default `^\s*(hey|hi|ok|okay|ay)?\s*jarvis[,.!?\s-]*`)
- [x] 4.2 Apply the strip on `/listen` requests with `source=wakeword`, post-ASR, pre-LLM
- [x] 4.3 On non-match, log `wake.strip_miss` at DEBUG including the first 32 chars of the transcript; fall through with the unstripped transcript
- [x] 4.4 Per-turn diagnostic SHALL include both `raw_transcript` and `stripped_transcript`
- [x] 4.5 `source=cli` (and any other non-wakeword source) SHALL bypass the strip
- [x] 4.6 Unit tests: one-shot strip, mis-transcription variants ("ay jarvis"), no-match fall-through, non-wakeword source bypass
- [x] 4.7 Empty-after-strip handling: if the post-strip transcript is empty or whitespace-only, POST `/play-canned/boop` to the satellite, skip LLM, skip canned ack, restore playback via `/unpause` if the duck had paused it, return `200` with `stripped_empty: true`, log `wake.stripped_empty` at INFO
- [x] 4.8 Unit tests: "hey jarvis" alone produces empty post-strip → late-boop dispatched, LLM not invoked, canned ack not played; whitespace-only also triggers short-circuit; non-empty stripped transcript proceeds normally

## 5. Audio-to-LLM path: prompt-adjust or retire (mac-studio)

- [x] 5.1 Pull per-turn diagnostics from the available history of wakeword turns to quantify how often the audio-to-LLM path is invoked and how often it produces a better outcome than the ASR path — see `design.md` D6 evidence table (UTM, 80 turns, audio-only fallback 10% of turns @ 100% success)
- [x] 5.2 Decide Option A (prompt-adjust to expect wake-phrase prefix) vs Option B (retire the audio path) — chose **Option A** (see design.md D6 decision note)
- [x] 5.3 If Option A: update the gemma audio-mode system prompt to instruct the model to ignore a leading "hey jarvis"
- [ ] 5.4 If Option B: remove the audio-to-LLM dispatch path; the retirement and any consequent spec edits SHALL land as a separate follow-up change (do NOT bundle into this change — keep scope tight) — N/A (chose Option A)
- [x] 5.5 Record the decision in this change's design.md before merge

## 6. Orchestrator: chime-duck on wake detection (mac-studio)

- [x] 6.1 In `/listening/start` handler, branch on chime state: when `chime.is_active()`, attenuate the chime sink ~20 dB instead of pausing the resolver
- [x] 6.2 Reuse the timer-chime volume-attenuate plumbing (already exists for the inverse case: chime ducks the radio)
- [x] 6.3 Return `{paused: false, chime_ducked: true}` in the chime-active case so logging is differentiable
- [x] 6.4 After `/listen` pipeline resolves, restore the chime sink to its pre-duck level UNLESS the resolved command silenced the chime via the existing chime context override
- [x] 6.5 Preserve the chime context override (`playback_control(stop)` → chime silence when `chime.is_active()`) — no change to that path
- [x] 6.6 Unit test: wake during chime issues attenuate-then-restore, not pause-then-unpause
- [x] 6.7 Unit test: wake during chime + resolved `Stop` command silences chime and does NOT call restore-volume

## 7. Specs and fixtures: rewire scenarios (repo-wide)

- [x] 7.1 Update Python wake-loop fixture tests that assert "boop plays before capture" to assert "capture opens immediately, no pre-capture audio"
- [x] 7.2 Add fixture test: one-shot capture — single utterance "hey jarvis play radio 4", dispatched WAV contains the wake phrase and the full command
- [x] 7.3 Add fixture test: orchestrator wake-phrase strip removes "hey jarvis" from the ASR transcript and the LLM prompt is "play radio 4"
- [x] 7.4 Add fixture test: no-speech bail triggers late-boop on the canned-ack sink (mocked sound device assertion)
- [x] 7.5 Update orchestrator tests that asserted "chime is not paused on wake" to assert "chime is volume-attenuated on wake" — N/A: no such test existed; the new behaviour is locked by `chime::tests::restore_after_listen_*` instead
- [x] 7.6 Run `openspec validate unified-barge-in --strict` and resolve any errors

## 8. Live validation (UTM, then Pi)

- [x] 8.1 `make deploy-utm` and run the UTM live `alsa`-mode wake E2E
- [x] 8.2 Manually validate: "hey jarvis play radio 4" said in one breath starts Radio 4, with no boop and no leading-syllable clipping; orchestrator log shows `stripped_transcript="play radio 4"` — validated 2026-05-12 (regex fast path + j-word strip)
- [x] 8.3 Manually validate: "hey jarvis" alone produces the late-boop after ≤1 s (from either the satellite-side no-speech bail or the orchestrator-side empty-after-strip path) — validated; tunables now `RADIOBOX_WAKE_VAD_NO_SPEECH_MS=500` first window, 3000 ms second window
- [x] 8.3a Manually validate: a slow-spoken "hey jarrrrvis" that bleeds past capture-open still produces a single late-boop (empty-after-strip path), not silence and not a misfired LLM call — validated via stripped_empty short-circuit; raw_transcript="hey jarvis." → empty → late-boop
- [x] 8.4 Manually validate: timer chime firing → "hey jarvis stop" silences the chime; chime is audibly attenuated during the capture window — validated. UTM caveat: aplay backend can't live-attenuate, so the chime is silenced for the listen window (still solves the drown-out problem); Pi's sounddevice path will do true attenuation
- [x] 8.5 Manually validate: timer chime firing → "hey jarvis what's the time" → chime is restored to full volume after `/listen` resolves — N/A on UTM (aplay backend can't seek-and-resume); sounddevice path on Pi will restore. Locked by `chime::tests::restore_after_listen_*` unit tests.
- [x] 8.6 Regression check: "hey jarvis stop" with radio playing still pauses, captures, and stops cleanly — validated (boop-then-listen path with `was_playing` gate skipping the preroll-rescue)
- [x] 8.7 `make deploy-pi` once UTM is green — validated 2026-05-12 via `make update-pi`
- [x] 8.8 Repeat 8.2–8.6 on the Pi with the production mic — validated 2026-05-12 on Jabra Chat 50 (XVF3800 ordered but not yet installed). All 8.2–8.6 scenarios pass with `RADIOBOX_WAKE_HARDWARE_AEC=true` letting the preroll-rescue fire through music.
- [x] 8.9 If the XVF3800 AEC reference routing has not yet ducked-music-aware behaviour, file a follow-up `.scratch/` issue against Slice 9 referencing the new `wake-word-loop` "AEC reference stream" requirement — filed: `.scratch/preroll-radio-bleed-needs-aec/`

## 9. Follow-ups discovered during UTM validation

- [ ] 9.1 Implement preroll-rescue heuristic: when first-window VAD bails on no-speech BUT preroll contains substantial speech (≥600 ms voiced), dispatch the preroll. Catches the "hey jarvis stop" one-shot case where OpenWakeWord fires after the short command is already over. **Done** in unified-barge-in scope (2026-05-12).
- [ ] 9.2 Suppress the preroll-rescue when `/listening/start` reports playback was active (`paused:true` or `chime_ducked:true`) — otherwise the rescue dispatches resolver/chime audio as if it were a command. **Done** in unified-barge-in scope (2026-05-12).
- [ ] 9.3 Boop-then-listen second window — late-boop fires AND a fresh ~3 s capture opens after the boop drains. Lets the user hear "go ahead" and speak the command. **Done** in unified-barge-in scope (2026-05-12).
- [ ] 9.4 Decide: "aye alright" canned ack overlaps with orchestrator confirmation on fast-path commands — filed as `.scratch/canned-ack-overlaps-confirmation/`. Out of scope for unified-barge-in; pick option D vs E in a follow-up change.
- [ ] 9.5 Radio bleed into preroll/capture when wake fires during playback — filed as `.scratch/preroll-radio-bleed-needs-aec/`. Software-only mitigations rejected; XVF3800 AEC (Slice 9) is the proper fix.
- [ ] 9.6 ASR strip pattern widened beyond the original spec: leading-punctuation tolerance, `(jarvis|java|jarbis|javid|jevis|…)` via `j\w+` wildcard, repeated wake phrases, find-last-occurrence semantics. Lived UTM evidence shaped this; the spec's default-pattern note in `speech-understanding/spec.md` is therefore a non-binding example. **Done** in unified-barge-in scope.
