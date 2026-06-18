## Why

The family asked for a conversational element: when a request can't be resolved, the device should say something like *"I didn't find that BBC content — what would you like to play?"* and then **listen with context** — accept the reply *without* requiring "hey jarvis" again, and understand a bare "Radio 4" as "play Radio 4" because a question is outstanding. This is the most user-visible UX gap versus commercial smart speakers, which all support a brief no-rewake follow-up after they speak.

Change 1 (`reify-conversation-entity`, archived 2026-06-17) deliberately landed the `Conversation` struct with the conversational fields **dormant**: `pending: Option<Clarification>` is always `None`, `phase` never reaches `AwaitingFollowUp`, and `deadline` is unused. This change **activates** those fields — it is the gated half of the conversation-entity work, sequenced after the wake-loop dispatch-path refactor because the no-wake capture window is a new path through the same satellite loop.

A capability needs a demonstrable user, so the BBC clarify-on-failure UX (from `.scratch/scoped-dispatch-ask-again-on-failure/`) is **folded in** as the first consumer: the re-armed mic is untestable end-to-end without at least one skill that opens the window.

## What Changes

- **NEW capability `continued-conversation`**: after a recoverable failure, the device speaks a short clarifying prompt and opens ONE bounded, VAD-gated follow-up window. The reply is dispatched without a wake word and resolved by a **layered resolution order** rather than a single candidate match: (1) an explicit **dismissal** ("nothing" / "not that" / "never mind") closes the window with a brief ack and runs nothing; (2) a reply that parses as a **confident, complete command on its own** ("play Billie Eilish on Spotify") runs as a fresh turn, superseding the outstanding question — the BBC clarify prompt *"what would you like to play?"* is an **open** question whose answer space is any play intent, so a full command is a legitimate answer; (3) a **bare fragment the context disambiguates** ("Radio 4") runs the implied action; (4) anything else (cross-talk, unparseable, low-confidence) is **silently discarded** and the window stays open until its deadline. Capped at one round (`rounds_used` ≤ 1); no infinite chain.
- **Activate the dormant `Conversation` fields**: `phase` reaches `AwaitingFollowUp`; `pending` is populated with the clarification payload; `deadline` bounds the open-mic window. The `Clarification` struct (today just `{ prompt }`) is expanded to the design shape: originating skill, clarification kind, candidate answers, original failed query, prompt spoken, rounds used.
- **Per-skill follow-up contract**: a skill opts a turn into a follow-up window by returning a follow-up window duration plus the clarification payload (the `follow_up_window_ms` field the `continued-conversation-no-rewake` triage confirmed is missing on `SkillOutcome` at `crates/radiobox-voice/src/skill.rs:89`). Absent → behaviour unchanged (back to wake-listening).
- **Satellite no-wake capture path**: the satellite re-arms a VAD-endpointed capture *without* OpenWakeWord when the pushed-down `expecting_followup` flag is set, until `followup_deadline`. The re-dispatched `/listen` carries `source=follow_up` and the originating epoch. This is the new dispatch path that wants the loop refactor to have landed first.
- **First consumer — BBC clarify-on-failure**: on recoverable scoped-dispatch failures (`NoToolCall` / `BadArgument` / `UnresolvedEntity`), a `dispatch_with_clarification(fut)` helper speaks a short prompt and opens the follow-up window, then re-enters the scoped dispatch with the new utterance. Capped at one round.

## Capabilities

### New Capabilities
- `continued-conversation`: a single context-carried follow-up turn without re-wake, opened only after a recoverable failure, resolved-in-context-or-discarded, capped at one round.

### Modified Capabilities
- `wake-word-loop`: NEW requirement — a no-wake follow-up capture window (the new dispatch path) that re-arms a VAD capture without OpenWakeWord while `expecting_followup` is set, dispatches with `source=follow_up` + epoch, and never itself opens a second window.
- `audio-duck-on-wake`: NEW requirement — the follow-up window holds the existing duck open across the prompt + the re-armed capture rather than restoring and re-ducking, so the user is not talking over un-ducked playback.
- `speech-understanding`: NEW requirement — the layered follow-up resolution: a `source=follow_up` utterance is first tested as a dismissal, then as a confident complete command, then as an in-context answer to the outstanding `pending` clarification (its answer space widened to "any play intent" for an open prompt); only an utterance that resolves to none of these is discarded without dispatch.

## Impact

- **Targets**: Mac Studio orchestrator (Rust) + Raspberry Pi satellite (Python). VM untouched.
- **Orchestrator (Rust)**: expand `Clarification` and wire `pending`/`phase`/`deadline` in `conversation.rs`; add the follow-up contract to `SkillOutcome` (`crates/radiobox-voice/src/skill.rs`); the resolve-in-context gate on the `source=follow_up` branch of `http/listen.rs`; the `dispatch_with_clarification` helper consumed by `skills/bbc.rs`.
- **Satellite (Python)**: `wakeword.py` mirrors `expecting_followup` + `followup_deadline`, re-arms a no-wake VAD capture, and dispatches `source=follow_up` with the epoch. This is a new branch in `run_loop`.
- **Sequencing / dependencies**: gated on **Change 1** (landed) and the **wake-loop dispatch-path refactor** (`.scratch/wake-loop-four-dispatch-paths-refactor/`, itself gated on the XVF3800 AEC slice) — the no-wake window is a new path through that loop; sequence after the refactor so they don't collide.
- **Scope boundary (first cut)**: IN — original turn + at most ONE context-carried follow-up; the BBC consumer. OUT — general multi-turn dialogue and topic-spanning follow-ups ("what about tomorrow?"), which are the picker last-turn-skill prior in Change 3.
- **No content-tier or VPN involvement.**
