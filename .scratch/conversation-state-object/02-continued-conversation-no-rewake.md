# Change 2: continued conversation — no-rewake follow-up + BBC "ask again"

Status: promoted (2026-06-17) → `openspec/changes/continued-conversation-no-rewake/` — proposal/design/tasks/spec deltas drafted; still GATED on the wake-loop dispatch-path refactor before the satellite groups start (Change 1 has landed)
Reported: 2026-06-16
Reporter: mazda (captured from an `/opsx:explore` session)

## The family's ask

A conversational element: when a request can't be resolved, the device should say
something like *"I didn't find that BBC content, what would you like to play?"* and
then **listen with context** — accept the reply *without* requiring "hey jarvis"
again, and understand a bare "Radio 4" as "play Radio 4" because a question is
outstanding.

## What this change does

Activates the fields Change 1 landed dormant (see [DESIGN.md](DESIGN.md)):

1. **`pending: Clarification`** — the "with context" payload: originating skill,
   the question asked, the candidate answers, the original failed query.
2. **`phase: AwaitingFollowUp` + `deadline`** — the session stays open for one
   bounded, VAD-gated window.
3. **No-wake capture path** on the satellite — `run_loop` re-arms capture when the
   pushed-down `expecting_followup` flag is set, until the deadline. This is the
   *new dispatch path* that wants the loop refactor to have landed first.
4. **`SkillOutcome.follow_up_window_ms`** (the field the
   [`continued-conversation-no-rewake`](../continued-conversation-no-rewake/) triage
   confirmed is missing at `crates/radiobox-voice/src/skill.rs:89`) — a skill
   returns it to open the window and populate `pending`.
5. **`source=follow_up`** on the re-dispatched `/listen` — the satellite reporting
   "this capture came from the follow-up window, epoch E."
6. **Resolve-in-context-or-discard** — the follow-up utterance is accepted only if
   it parses as a valid answer to `pending` (a station / programme / "never mind").
   Anything else (kitchen cross-talk) is silently dropped, not acted on. This is the
   primary false-trigger guard for an open no-wake mic on a shared family device.

## First consumer (folded in — a capability needs a demonstrable user)

The BBC clarify-on-failure UX from
[`.scratch/scoped-dispatch-ask-again-on-failure/`](../scoped-dispatch-ask-again-on-failure/):
on recoverable scoped-dispatch failures (`NoToolCall` / `BadArgument` /
`UnresolvedEntity`), speak a short prompt and open the follow-up window via a
`dispatch_with_clarification(fut)` helper. Capped at one round (`rounds_used`).
This is folded into Change 2 rather than split out — the re-armed mic is
untestable end-to-end without at least one skill that uses it.

## Scope boundary (first cut)

- IN: original turn + at most ONE context-carried follow-up; the BBC consumer.
- OUT: general multi-turn dialogue, topic-spanning follow-ups ("what about
  tomorrow?") — that's the picker last-turn-skill prior in Change 3.

## Dependencies

- **Change 1** must land (the entity + dormant fields).
- **Wake-loop dispatch-path refactor**
  ([`.scratch/wake-loop-four-dispatch-paths-refactor/`](../wake-loop-four-dispatch-paths-refactor/),
  itself gated on the XVF3800 AEC slice) — the no-wake window is a new path through
  that loop; sequence after the refactor so they don't collide.

## Open decisions (product — for the design step)

- **Disengagement** on `deadline` expiry: silent close / soft "okay, never mind" /
  chime?
- **Trigger surface**: only-after-failure (safe, rare mic-open) — confirmed as the
  first cut — vs after-every-successful-turn (chatty, higher false-trigger risk),
  deferred.
- **Ack on barge-in / supersede** so the user knows they were heard and doesn't
  re-ask a third time.
- **Resolve-in-context gate strictness**: only `pending.candidates` vs re-run the
  picker with `skill` as a soft prior.

## Spec deltas

- `continued-conversation` — NEW capability: follow-up turn without re-wake.
- `wake-word-loop` — the no-wake capture window (new dispatch path).
- `audio-duck-on-wake` — the follow-up window reuses the duck.
- `speech-understanding` — the resolve-in-context gate.

## Comments

(none yet)
