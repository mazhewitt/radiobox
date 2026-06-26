# Conversation state object — reify the turn/session entity

Status: in-progress — Change 1 SHIPPED (`openspec/changes/archive/2026-06-17-reify-conversation-entity/`) and Change 2 SHIPPED (`openspec/changes/archive/2026-06-25-continued-conversation-no-rewake/`); only Change 3 remains, deferred
Reported: 2026-06-16
Reporter: mazda (captured from an `/opsx:explore` session)

## The one-line intent

Radiobox has no first-class object for "the conversation in progress." A turn is a
*verb* (the pure decisions in `satellite/src/turn_policy.py`), never a *noun* that
actors can point at and ask questions about. Two separate needs both bottom out in
that same absence, so we reify it once:

1. **A bug** — a slow turn + an impatient retry produces overlapping requests and
   overlapping spoken responses, because nothing owns *which turn is live*.
2. **A feature** — the family asked for a conversational element ("I didn't find
   that BBC content, what would you like to play?" then listen *with context*),
   which needs cross-turn state that nothing owns *what we were talking about*.

Same missing entity, seen from two sides. See [DESIGN.md](DESIGN.md) for the
end-state sketch (the `Conversation` struct, the two-axis identity model, the
bi-homed orchestrator/satellite split).

## Why this is a collection, not one change

The work has a fault line: half is **shippable now** (the bug fix) and half is
**gated** behind the XVF3800 AEC slice → the wake-loop dispatch-path refactor (the
no-wake follow-up capture path). Bundling them buries a ship-today reliability fix
behind hardware work it doesn't need. So we split along the gating boundary, and
**design the whole struct now but land it incrementally** — Change 1 lands the full
struct with the conversational fields *dormant*; Change 2 activates them. No struct
rework between changes.

```
  XVF3800 AEC (S9) ─► dispatch-path refactor ─┐
                                              ▼
   01 reify entity + ──────────► 02 continued-conversation
      single-response            (no-rewake follow-up + BBC "ask again" consumer)
      guarantee (NOT gated)            │
      FIXES the overlap bug            ▼
                              03 picker last-turn-skill prior (defer)
```

## The changes

- **Change 1 — SHIPPED.** The entity + the override/single-response guarantee; fixes
  the overlap bug. Promoted and archived as
  `openspec/changes/archive/2026-06-17-reify-conversation-entity/` (scratch source
  `01-…` removed on promotion).
- **Change 2 — SHIPPED.** Activates the dormant fields: no-wake follow-up window +
  the BBC clarify-on-failure consumer. Promoted and archived as
  `openspec/changes/archive/2026-06-25-continued-conversation-no-rewake/` (folded in
  the former `scoped-dispatch-ask-again-on-failure` scratch item; both scratch
  sources removed on promotion).
- [03-picker-last-turn-skill-prior.md](03-picker-last-turn-skill-prior.md)
  — **Change 3.** Deferred. Only if topic-spanning follow-ups ("what about
  tomorrow?") get prioritized. Needs Change 2 (now shipped) as its base.

## First-cut scope decision (recorded 2026-06-16)

- **Epoch granularity: per turn** (per capture window) — needed so a mid-session
  barge-in can supersede a follow-up.
- **Bounded session: original turn + at most one context-carried follow-up**
  (`rounds_used` capped at 1). The session spans those two turns; it can't grow past
  one. General multi-turn dialogue is explicitly out of the first cut.

## Related existing scratch / specs

- The wake-loop dispatch-path refactor (the loop refactor Change 2 was sequenced
  after) shipped 2026-06-18 — collapsed to 2 paths once XVF3800 AEC landed.
- Spec deltas land in `spoken-response`, `wake-word-loop`, `audio-duck-on-wake`,
  `speech-understanding`, `skill-routing`.

## Comments

(none yet)
