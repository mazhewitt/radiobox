# Continued conversation: follow-up turns without re-wake

Status: ready-for-human (triaged 2026-06-14) — a substantial cross-cutting FEATURE, not a bug; needs a go/no-go + sequencing decision before promotion

## Triage (2026-06-14)

Confirmed against code: `SkillOutcome` is at `crates/radiobox-voice/src/skill.rs:89`
and has no `follow_up_window_ms` field; `/listen` has no `source=follow_up` notion.
So the implementation sketch below is accurate and unstarted.

This is a coherent, sizeable feature spanning the satellite loop, the orchestrator
per-skill contract (`SkillOutcome` gains `follow_up_window_ms`), the `/listen`
response shape, and a `wake-word-loop` spec change. It is product-scale, not a
quick fix, and it explicitly **touches the same loop** as
`.scratch/wake-loop-four-dispatch-paths-refactor/` (which is itself gated on
Slice 9 / XVF3800 AEC). Recommend: decide go/no-go; if go, promote to an OpenSpec
change and **sequence it after the dispatch-path refactor** so they don't collide
on the wake loop. Sub-concern (picker ownership across turns) tracked in
`02-skill-ownership-across-turns.md`.

## What

After the orchestrator's response, the satellite SHOULD open a brief
follow-up VAD window so the user can issue a corrective or related
command WITHOUT re-saying "hey jarvis". Matches the Alexa / Google
Home pattern that users expect.

Examples:
- "Hey jarvis, play Radio 4." → *Radio 4 plays.* → "Actually, make it
  6 Music." → 6 Music plays. (No second "hey jarvis".)
- "Hey jarvis, set a 10 minute timer." → *"Timer set."* → "No, make it
  15." → timer extended.
- "Hey jarvis, what's on Radio 4?" → *"PM with Evan Davis."* → "Play
  it" → starts PM.

## Why this matters

It's the most user-visible UX gap vs commercial smart speakers. The
"talk to it like a conversation" model is what makes those devices
feel responsive; ours currently requires the wake-word as a hard
boundary on every turn, which feels formal/repetitive when the user
is iterating on a recent action.

## Why not just always-listen?

We don't want to send every utterance through the pipeline — privacy,
LLM cost, false positives. A follow-up window is bounded:

- Opens only AFTER a successful orchestrator response
- Stays open for ~4-6 s (enough to start a sentence after hearing the
  confirmation)
- Closes on either: dispatch (user spoke), no-speech timeout, or a
  silence-then-end-of-speech endpoint

So this is a conditional always-listen-for-N-seconds-after-response,
not a global change.

## Implementation sketch

### Satellite

After a `dispatch_async` call, if the orchestrator's response (we'd
need to await it now, or accept a follow-up hint in the response
shape) says `follow_up_window: true`, open a fresh VAD-endpointed
capture WITHOUT going through OpenWakeWord. Dispatch any captured
audio as `/listen` with `source=follow_up` (new source value).

The orchestrator's response would need a new optional field:

```json
{"ok": true, "tool": "play_live_radio", "result": {...},
 "follow_up_window_ms": 5000}
```

When present, the satellite opens the follow-up window for that
many ms. When absent, behaviour is unchanged (back to wake-listening).

### Orchestrator

Per-skill decision on whether to offer the follow-up. Initial set:

- `play_live_radio` / `play_audio` — yes (5 s window for "actually,
  make it X" / "pause" / "louder")
- `playback_control` — yes (5 s window for "louder" / "go back" /
  "what is this")
- `start_timer` — yes (5 s window for "no make it 15" / "cancel")
- `now_playing` — yes (5 s for "play it")
- `add_to_shopping_list` — no (one-shot action)
- `stop_everything` — no (the user just panic-stopped; don't re-listen)

Source-aware: `/listen` requests with `source=follow_up` SHALL NOT
themselves spawn another follow-up window (no infinite chain). One
hop only.

### Spec impact

New requirement in `wake-word-loop` (or a new capability
`continued-conversation`): "Follow-up capture window after successful
voice response". Touches the response shape on `/listen`, the satellite
loop, and the per-skill outcome contract (`SkillOutcome` could gain a
`follow_up_window_ms: Option<u64>` field).

### Live validation targets

- "hey jarvis play radio 4" → *Radio 4 plays.* → (no wake word) "make
  it 6 Music" → 6 Music plays
- "hey jarvis set a 10 minute timer" → *"Timer set."* → "no make it
  20 minutes" → timer adjusted
- Verify follow-up does NOT chain: a `source=follow_up` request that
  resolves successfully MUST return to wake-listening, not open
  another follow-up

## Related

- `openspec/specs/wake-word-loop/spec.md` — the capability this would
  modify
- `.scratch/wake-loop-four-dispatch-paths-refactor/` — coordinate the
  follow-up flow with the dispatch-path refactor (they touch the same
  loop)
