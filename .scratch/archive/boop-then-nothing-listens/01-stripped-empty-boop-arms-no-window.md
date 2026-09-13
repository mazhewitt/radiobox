# The `stripped_empty` boop is a "go ahead" cue with nothing listening behind it

Status: done — closed 2026-09-13 on Loki evidence (see Comments); archived
Priority: high
Reported: 2026-07-29
Reporter: mazda (prod — "you get the tick and the boop and it doesn't listen")

## Symptom

User says "Hey Jarvis", pauses, and hears **tick** then **boop** ~700 ms
apart. They then speak their command into a box that is already back to bare
wake-listening. No response, no error, no "I didn't catch that". Saying the
whole thing in one breath works every time.

The boop is the problem: everywhere else in the system it means *"go ahead,
I'm still listening"* (`satellite/src/windows.py:56-62` says so in as many
words, and it is followed by a real 3 s capture window). On this path it is
played as a *"nothing heard"* cue and the turn is already over. Same sound,
opposite meaning — so a patient user waits for a window that does not exist.

## Evidence (Loki, Pi, 2026-07-29 UTC — turn `b4e891f9-37a9-4549-a34c-a9c04c21eac7`)

```
05:08:34,106 [wake] wake detected model=hey_jarvis confidence=0.991 capturing 4000 ms
05:08:34,319 [wake] wake.capture_open t_since_detect_ms=212 preroll_bytes=20480
                    → window 1 dispatches            ♦ TICK
05:08:34,838 [wake] capture flush: dropped 36 buffered frame(s) post-turn (ghost-wake guard)
05:08:35,353 [orch] wake.stripped_empty: wake-phrase-only transcript — short-circuiting
                    to late-boop raw_transcript=hey, jarvis. stripped_fuzzy=false
                                                  ♦ BOOP
05:08:35,354 [wake] ack.cancelled_by_result reason=play_canned turn_id=b4e891f9-…
05:08:35,573 [wake] dispatch to http://127.0.0.1:8080/listen ok (HTTP 200)
```

Spans:

- `wake.capture` — `dur_ms=312, vad_endpointed=true, vad_speech_ms=192,`
  `preroll_boundary_speech=true, wake_to_command_gap_ms=235`
- `orch.recv` — `dur_ms=910, ok=true, attrs.stripped_empty=true, epoch=4`

Note the ordering: the satellite ran its per-turn cleanup and flushed the
capture queue at **34.838** — a full **515 ms before the boop was played**.
The dispatch itself is off-thread (`dispatch.dispatch_async`,
`satellite/src/dispatch.py:150-169`), so the detect loop had already returned
to plain OpenWakeWord listening. Nothing is armed when the cue lands.

Frequency: **6 `wake.stripped_empty` in the last 7 days**, every one with
`raw_transcript` = "hey, jarvis." or "hey jarvis!". Same-session sibling turns
(`8b1086d2` "hey jarvis, play radio 4", `7d393498` "…set volume 7") both
completed normally in one breath.

## Root cause

`short_circuit_empty_turn` (`crates/radiobox-orchestrator/src/http/listen/mod.rs:45-97`)
does three things and then stops:

1. `state.satellite_client.play_canned("boop")`
2. `state.conversation.complete(state, None)` — closes the listen window,
   restores the duck
3. returns `ok(None, json!({"stripped_empty": true}))`

It never calls `attach_follow_up_signal` (`crates/radiobox-orchestrator/src/http/mod.rs:122`),
so the response carries no `expecting_followup` / `followup_window_ms`.
`follow_up.parse_follow_up_signal` (`satellite/src/follow_up.py:35-54`) returns
`None`, `arm_follow_up` stores nothing, and the detect loop's
`take_pending_follow_up()` finds no arm on its next iteration. The satellite
never opens a window.

**Why window 1 dispatched a bare wake phrase at all:** `preroll_boundary_speech=true`
set `window1_min_speech_ms = 0` (`satellite/src/wake_turn.py:152-167`), so a
single 32 ms VAD chunk of the wake word's own trailing decay latched
`speech_seen` — hence `vad_speech_ms=192` and a dispatch instead of a
no-speech bail.

## Already known, but only as a trade-off

This is the disclosed side effect of `voice-reliability/02-vad-short-command-endpointing`
(see its Comments, line 24: *"2/5 bare-wake clips (`eb87a8c3`, `cdbef4f0`) now
dispatch and end via the orchestrator's stripped_empty boop (no second
window)"*), and it is pinned in the spec at
`openspec/specs/wake-word-loop/spec.md:262-266` — including the explicit
"the after-boop second window … is NOT reached for this turn" clause.

What the spec did **not** reckon with is that the cue for this path is the
*same WAV* as the "go ahead" cue. The acoustic ambiguity in window 1 is
genuinely unseparable (02 proved that empirically against the false-wake
corpus) and is not what this issue disputes. The bug is the **response** to
it: an unseparable input should degrade to "ask again", not to a cue that
lies about the box's state. That is exactly the voice-reliability design rule
— *every stage must be able to say "unsure", and unsure degrades to
clarification, never to silence*.

## Fix directions (pick during triage)

1. **Arm a follow-up window from the short-circuit** (preferred, reuses
   existing machinery). Call `attach_follow_up_signal(&mut result, ~6000)`
   instead of completing the conversation, so the boop keeps its one meaning
   and `windows._run_follow_up_window` handles the reply. The satellite side
   needs **no change** — `_dispatch_and_arm` already arms from the response
   (`satellite/src/dispatch.py:134-147`).
   Open design questions for this route:
   - The listen window/duck must be held open rather than
     `conversation.complete()`'d, mirroring the clarifying-prompt path.
   - A command spoken into that window dispatches with `source="follow_up"`.
     Confirm it routes as an ordinary command and not as an answer to a
     clarifying prompt, and that the `rounds_used` cap does the right thing.
     Related: `.scratch/voice-turn-mixup/01-followup-wake-prefix-not-stripped.md`.
2. **Give the path its own cue.** Cheapest possible change: play
   `i-didnt-catch-that` (or a distinct "say again?") instead of `boop`, so at
   minimum the user is told the turn ended rather than being invited to speak.
   Does not recover the turn, but stops the lie. Could ship alongside 1.
3. **Suppress the dispatch instead.** Have the satellite recognise a
   window-1 capture that is plausibly wake-phrase-only and route it to the
   local boop-then-listen second window. Rejected upstream in 02 as
   unseparable on amplitude/duration; only revisit with a new signal
   (e.g. an on-device wake-phrase-only classifier over the clip corpus).

Acceptance sketch: on the Pi, "Hey Jarvis" + 1 s pause + "play radio 4"
completes the turn, whichever of the two window-1 outcomes occurs, and the
`wake.stripped_empty` count no longer implies an abandoned turn.

## Files

- `crates/radiobox-orchestrator/src/http/listen/mod.rs:45-97` (`short_circuit_empty_turn`)
- `crates/radiobox-orchestrator/src/http/mod.rs:122` (`attach_follow_up_signal`)
- `satellite/src/wake_turn.py:152-167` (relaxed window-1 gate)
- `satellite/src/follow_up.py:35-54`, `satellite/src/dispatch.py:134-169`
- `openspec/specs/wake-word-loop/spec.md:262-266` (the pinned trade-off — needs
  amending with whichever fix lands)
- Sibling: [02-after-boop-window-too-short.md](02-after-boop-window-too-short.md)
- Lineage: `.scratch/voice-reliability/02-vad-short-command-endpointing.md`

## Repro / replay

Wake clip for the failing turn is on the NAS:
`/volume1/docker/radiobox-logs/wake-clips/date=2026-07-29/20260729T050834Z_b4e891f9-37a9-4549-a34c-a9c04c21eac7_c0.9910.wav`
(38444 bytes — preroll + window 1, i.e. "hey jarvis" and nothing else).
Replayable through `satellite/tools/replay_vad.py`.

LogQL for the population:
`{unit="radiobox-orchestrator.service"} |= "wake.stripped_empty"`

## Comments

**2026-07-29 (implemented — fix direction 1, but landing on the satellite's
own after-boop window rather than the clarification follow-up window):**

The fix as filed said "call `attach_follow_up_signal` and let
`_run_follow_up_window` handle the reply". Reading that path through, it would
have made the paused turn *worse* than the one-breath turn in three ways: an
extra Gemma decider hop before routing, `route_picker_only` instead of the
full claim→picker→aggregator route (picker-confident-or-discard), and the
one-hop cap suppressing a skill's own clarification ("which Archers?") on a
turn that would have got one in a single breath. The clarification window
answers *a question the box asked*; a re-prompted command is not that.

So the signal is its own thing — `expecting_reprompt`, no duration — and it
opens the window the satellite ALREADY has for exactly this: the after-boop
second window. The two paths now converge; the only difference is which side
played the boop:

- **Orchestrator** (`http/listen/mod.rs`): `short_circuit_empty_turn` holds
  the listen window (and the duck) instead of completing it, and returns
  `{"stripped_empty": true, "expecting_reprompt": true}`. Gated by
  `should_reprompt(source, marker)` — `source=wakeword` AND `stripped_empty`
  only. `source=follow_up` keeps the old behaviour (one hop), and so does the
  `(beep)` non-speech discard: that transcript is usually the box hearing its
  own boop, and re-prompting there would loop boop → "(beep)" → boop.
- **Satellite** (`follow_up.py`, `windows.py`, `detect_loop.py`): the arm
  gained a `kind`; a `KIND_REPROMPT` arm runs `_run_reprompt_window`, which is
  `_run_second_window` with the boop and the warm-up gate wait suppressed (the
  amp is demonstrably open — a boop just came out of it). The capture
  dispatches `source=wakeword` under the ORIGINATING turn_id/epoch/confidence,
  so it routes exactly as one breath would and stays one Loki trace. Its own
  response can never arm a second re-prompt (`allow_reprompt=False`), though a
  skill's clarification window still opens normally.

Both windows emit `wake.capture_after_boop`, now with a `reprompt` attr — so
02's population query keeps working and the two entries stay countable apart.

Tests: `crates/radiobox-orchestrator/tests/http_listen_follow_up.rs::wake_phrase_only_transcript_reprompts_and_holds_the_listen_window`
(the two existing `stripped_empty` tests are the guards for the paths that
must NOT re-prompt), and `satellite/tests/test_wakeword_reprompt.py` (6,
including a `run_loop` end-to-end). `make test-local` green.

Specs amended: `wake-word-loop` (the pinned trade-off scenario at ~257, the
late-boop requirement, and the no-wake window requirement) and
`speech-understanding` (the empty-post-strip requirement + scenario).

**Deploy note (corrected 2026-07-31):** an orchestrator that re-prompts at a
satellite too old to understand `expecting_reprompt` holds the duck until the
20 s listen watchdog. In PROD this cannot happen — `radiobox-pi` runs both
`radiobox-orchestrator` and `radiobox-wakeword`, so `make update-pi` ships
them together and the Mac Studio hosts only ASR + Ollama. The skew is
reachable only on the DEV split (orchestrator on the Fusion VM, satellite on
the Pi), where the two are deployed by different targets. An earlier version
of this note generalised the dev topology to prod and was wrong; the same
error is in the commit message of `7d9f5cad`, which is not being rewritten.

**Not addressed here:** how patient that window is. Sibling
[02](02-after-boop-window-too-short.md) — 20 of 46 second windows time out at
the 3 s ceiling — now governs BOTH entries into it, which makes it the more
valuable of the two to fix next.

**2026-09-13 (Claude, triage sweep):** Closed on production evidence rather than the spoken check nobody did. Loki, last
30 days: `orch.recv` spans carrying `stripped_empty:true, reprompt:true` are live
(most recent 2026-09-12 17:42, two turns), i.e. the short-circuit is re-prompting
into the satellite window exactly as shipped, and six weeks in prod produced no
re-report of "tick, boop, doesn't listen".
