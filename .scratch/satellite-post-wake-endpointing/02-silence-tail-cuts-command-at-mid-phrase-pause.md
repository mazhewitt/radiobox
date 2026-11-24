# Window-1 silence tail (300 ms) cuts a command at a mid-phrase pause: "put eggs on the..."

Status: code landed 2026-11-12, human Pi check (task 1.6: say 'hey jarvis, put eggs on the...', pause, 'shopping list') outstanding — was: ready-for-agent (refined 2026-11-11, Maz — **option C: a trailing-ellipsis transcript with no deterministic pre-claim opens a continuation window (boop only), and the joined text is routed; the window-1 tail change is decided later from 01's clip-tail data**; see "## Refined 2026-11-11") — was: needs-triage
Priority: low–medium (one observed occurrence. The user re-woke and the retry failed for a separate reason, `.scratch/deferred-ack-then-silence/01`.)
Reported: 2026-10-19
Reporter: Claude (post-deploy check for wake-warmup-boop-race/02. Live turn by Maz.)

Sibling of `01`. 01 is the no-speech bail (window 1 closes after 500 ms when
speech never latches). This one is the other exit: speech **did** latch, and
the 300 ms end-of-speech tail closed the window at a pause inside the command.

## What happened

Turn `36a6fb51-1034-4c77-ab47-b068ba947c2a`, 2026-10-18 (Pi, UTC):

```
17:37:35.004 wake   wake detected confidence=0.962 (verifier 0.9589)
17:37:35.016 wake   wake.capture_open preroll_bytes=20480 (640 ms)
             wake   wake.capture 750 ms: vad_endpointed=true vad_speech_ms=224 wake_to_command_gap_ms=76 no_speech_bailed=false
17:37:36.951 orch   raw_transcript="jarvis, put eggs on the..."   (whisper's own trailing ellipsis)
17:37:37.298 wake   ack.fired_deferred right_you_are.wav
17:37:38.434 orch   scoped shopping-list intent: no tool → no_route_response=teaching (spoken, 9.8 s)
17:37:40.249 wake   user re-wakes over the teaching reply
```

The span named `orch.tts.error` with `ok:true` and 9763 ms is the teaching
backstop spoken through `speak_error`, **not** a TTS failure. The span name is
misleading.

## Why

Window 1 ends after `RADIOBOX_WAKE_VAD_TAIL_MS` of silence once speech has
latched (default `DEFAULT_VAD_TAIL_MS = 300`, `satellite/src/config.py:26`;
loop in `satellite/src/vad_capture.py`). Most of "put eggs on the" was
probably said in one breath with the wake phrase (preroll), then a short
"…shopping list" hesitation exceeded 300 ms. Listen to the clip to confirm.

## Fix candidates

- Use whisper's trailing `...` (truncation marker) as a cheap orchestrator
  signal: open a follow-up window, e.g. "on the…?", instead of routing a
  truncated command to a skill and speaking the teaching backstop.
- Raise the window-1 tail (e.g. 500–700 ms). This has the same measurement
  problem as 01: the clip ends at the cut, so the audio a longer tail would
  have heard is never saved. See 01's Comments for the unblock (record past
  the endpoint).

## Evidence

- NAS clip: `20261018T173735Z_36a6fb51-1034-4c77-ab47-b068ba947c2a_c0.9624.wav`.
- Logs: `podman logs radiobox-wakeword` / `radiobox-orchestrator` on the Pi, 2026-10-18 17:37Z.

## Refined 2026-11-11 (Maz + Claude) — ready-for-agent

### Decisions (Maz, option C)

1. **Now: an ellipsis opens a continuation window.** When the post-strip transcript ends in
   whisper's truncation marker (`...` or `…`) **and no deterministic pre-claim matches it**:
   - don't route it;
   - arm a follow-up window whose cue is **the boop only**, with no spoken prompt;
   - join the held prefix to the next capture's transcript (`"put eggs on the"` +
     `"shopping list"` → `"put eggs on the shopping list"`);
   - route the joined text as a normal command, with the regex pre-claims first.
2. **Later: the window-1 tail** (`RADIOBOX_WAKE_VAD_TAIL_MS`, 300 ms) is **not changed here**.
   Decide it from `01`'s clip-tail data, about 2 weeks after `01` is on the Pi.

### Facts checked 2026-11-11

- **Prod Loki, 2026-10-12 → 2026-11-11:** 224 `post-ASR transcript ready` lines. **3 end in `...`
  (1.3 %), and all 3 are real truncations:**
  - "jarvis, put eggs on the..."
  - "hi jarvis, put tinned tomatoes and non-alcoholic fizz on the..."
  - "hey jarvis, play..."

  The query: `{unit="radiobox-orchestrator.service"} |= "post-ASR transcript ready"`, parse
  `raw_transcript=(.*?) stripped_transcript=`, run through `ssh radiobox-pi curl` against NAS
  Loki.
- **Where to hook it:** the transcript is logged and stripped in
  `crates/radiobox-orchestrator/src/http/listen/mod.rs` (~313-322, `wake_phrase::strip_wakeword` /
  `maybe_strip`). Follow-up signalling is in `http/listen/follow_up.rs`. The envelope field
  `expecting_followup` is written in `http/mod.rs` ~123-129.
- **Pending prompts:** the existing kinds are `ClarificationKind`
  (`crates/radiobox-voice/src/skill.rs:96`): `WhichStation`, `WhichProgramme`, `PickFrom`, and
  the open kind `RepeatThat`. Open-prompt replies go through the follow-up decider; see
  `bbc-resume-after-pause/03` (refined today), which changes how open-prompt replies are
  handled.
- **The deferred ack** may already have played ("right you are") before the continuation
  boop. `deferred-ack-then-silence/01` unit 1 doesn't retract an ack when the reply arms a
  follow-up, so ack then boop is the expected sequence. Accept it.

### Unit 1 — continuation window (orchestrator; satellite only if the boop is missing)

1. Add a **pure function** `continuation_needed(stripped_transcript, preclaim_matched) -> Option<prefix>`.
   - It returns `Some(prefix without the marker and trailing punctuation or space)` only when
     the text ends in `...` or `…` and no pre-claim matched.
   - An empty prefix after stripping ("hey jarvis...") is **not** a continuation. Leave it on
     today's empty-after-strip path.
2. **Run the pre-claims first.** A complete command with a trailing ellipsis that a regex
   pre-claim recognises ("stop...", "pause...") routes as today.
3. **On a continuation:**
   - store pending state holding `prefix` and the turn epoch, for example a new pending kind
     `Continuation`. **Don't** reuse `RepeatThat`: a continuation reply must not go through the
     follow-up decider, because it is joined text, not an answer;
   - return a reply with no `tts` and `expecting_followup` set, with the normal follow-up
     window;
   - record `continuation_opened prefix_len=<n>` on the turn span or log.
4. **On the next capture inside the window:**
   - join `prefix + " " + reply` and route the joined text through the full router: regex
     pre-claims, picker, skills;
   - log `continuation_joined`;
   - if the reply itself is "stop", "never mind" or a courtesy phrase, honour it and drop the
     prefix;
   - if the window expires with no speech, do what an expired follow-up window does today,
     silently, and drop the prefix.
5. **The boop:** confirm the satellite plays its normal "listening" boop when it arms a
   follow-up window for a reply with **no `tts`**. If it doesn't, add exactly that and nothing
   else. A pure function in `turn_policy.py`, like the neighbouring rules, with a pytest.
6. **Supersede:** a new wake (a higher epoch) drops the pending prefix.

### Tests

- **Orchestrator (unit):**
  - all 3 prod transcripts open a continuation;
  - "stop..." routes as stop;
  - "hey jarvis..." doesn't open one;
  - "…" (unicode) and "..." both work;
  - joining "put eggs on the" + "shopping list" routes to shopping-list with item `eggs`. Via
    the regex once `deferred-ack-then-silence/01` unit 2 widens it; otherwise via the scoped
    LLM path, with a stub;
  - "never mind" as the reply drops the prefix;
  - window expiry drops the prefix;
  - a new wake drops the prefix.
- **Mutation checks:**
  - removing the pre-claim-first check reds the "stop..." test;
  - removing the join reds the shopping-list test.
- **Contract:** if the `/listen` envelope gains or changes a field, regenerate fixtures per
  CLAUDE.md. Prefer reusing `expecting_followup` and changing nothing.
- **VM e2e (if cheap):** `/say "put eggs on the..."` → envelope has `expecting_followup`; then
  `/say "shopping list"` → shopping-list tool called.

### Human check after the Pi deploy

Say "hey jarvis, put eggs on the…", pause, then "shopping list". You hear a boop, then a
confirmation, and eggs land on the WhatsApp list. Loki shows `continuation_opened` and then
`continuation_joined`.

### Later (not this unit)

About 2 weeks after `01` (clip tail) is on the Pi, compare how often speech resumes within
300–700 ms after a window-1 endpoint against the clip tails. Then decide whether to raise
`RADIOBOX_WAKE_VAD_TAIL_MS`.

## Comments

### 2026-11-12 (scratch-loop, opus-implementer + adversarial-critic)

Option C continuation window landed (retry; all four confirmed critic findings fixed). `make test-local` EXIT=0; `make test-all` (Fusion VM leg) not run.

- Activations: `route_or_open_continuation` returns `ContinuationRoute::{Routed, Held(HeldTurn)}`; `HeldTurn::finish` records the opened/superseded truncated capture (intent.skill=continuation) via new `TurnEndingKind::ContinuationHeld { opened }`; the joined turn records the joined transcript.
- Spec deltas: continued-conversation MODIFIES the bounded-window and layered-order requirements; speech-understanding MODIFIES the command-first requirement. `openspec validate --strict` passes. follow-up-open-prompt-answer must be archived first.
- Boop: orchestrator `play_canned("boop")` removed; satellite cues a tts-less follow-up arm via pure `turn_policy.plan_follow_up_cue(prompt_spoken)` (warm-up gate, late-boop, 250 ms drain); envelope unchanged.
- new_wake test rewritten (/listening/start + source=follow_up); mutation-checked (8 mutations, all red).
- Size gate: extracted `http/listen/endings.rs` (mod.rs 928 -> 875).
- Tests: tests/http_listen_continuation.rs (truncated_capture_and_joined_turn_each_record_an_activation, new_wake_drops_the_prefix), turn_decision_tests.rs::turn_ending_table, satellite test_turn_policy.py / test_wakeword_follow_up.py cue and arm tests.
- Rebutted: wake_phrase_with_ellipsis_is_not_a_continuation takes the stripped-empty short-circuit at /listen level, as the decision requires; the guard is unit-tested in continuation_tests.rs.
- Outstanding: human Pi check (task 1.6); window-1 tail decision stays deferred to 01's data.

**2026-11-24 — a second occurrence, with Spotify playing.** Pi, 2026-11-23 19:02:16 UTC,
turn `4e0ebc5e`: said "stop playing", prod heard "play...", the continuation window
opened, nothing followed, and its capture came back as an invented transcript
(discarded, late boop). The user re-woke and "stop playing" worked. Two things differ
from the eggs case:

- `listening/start` timed out at the satellite's 0.5 s (`listening/start failed;
  proceeding without pause`): the Spotify pause is a Web API round trip, and the
  `paused` event landed 90 ms after the capture opened. The other wakes that evening
  took 320–380 ms to open the capture with Spotify playing, against 10 ms with nothing
  to pause, so this one was the slow tail of a call that is always close to the limit.
- `vad_speech_ms` was 352 for a phrase that takes about 700 ms.

The full wake clip transcribes as "hey jarvis, stop playing." through
`radiobox-asr-server` with the prod prompt, so the loss is in what was sent, not in ASR.
